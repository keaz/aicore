//! Tests that cannot find a mistake (`E4019`, `E4020`).
//!
//! `liyana test` says "passed" about an empty test too. Each warning here has to be right, so
//! what this module does not understand counts as a check: a call of C code, or a condition
//! that calls a function.

use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet};

use super::intervals::{is_same_value, prove_invariant, Env, ProofState, TypeNames};
use super::values::Value;
use super::{head_of, module_for_item, says_something, SourceFiles, ROOT_MODULE};
use crate::allocation_limit::ALLOCATION_LIMIT;
use crate::ast::{encode_internal_type_alias, BinOp, UnaryOp};
use crate::const_eval::{eval_expr, ConstLookup, ConstValue};
use crate::diagnostics::Diagnostic;
use crate::ir;
use crate::span::Span;
use crate::totality::{for_each_child, Child};
use crate::type_names::written;
use crate::typecheck::{IndirectUseKind, TypecheckOutput, UNREACHABLE_BUILTIN};

/// Whether `diagnostic` is about a clause, a test or an assertion that says nothing.
pub(crate) fn is_about_weak_checks(diagnostic: &Diagnostic) -> bool {
    matches!(diagnostic.code.as_str(), "E4018" | "E4019" | "E4020")
}

/// What a function of `std.testing` checks: its first argument, or the first two. The tests
/// of a file without that import have such functions too (`program_tests`).
#[derive(Clone, Copy)]
enum Assertion {
    IsTrue,
    Compares(BinOp),
}

impl Assertion {
    fn of_name(name: &str) -> Option<Self> {
        Some(match name {
            "assert" | "assert_msg" => Self::IsTrue,
            "assert_eq" | "assert_eq_msg" => Self::Compares(BinOp::Eq),
            "assert_ne" | "assert_ne_msg" => Self::Compares(BinOp::Ne),
            _ => return None,
        })
    }
}

/// A struct can contain itself, in a `Box`.
const MAX_DEPTH: usize = 4;

/// The function of `std.env` that ends the program.
const EXIT: &str = "exit";

/// Reports each test that checks nothing (`E4019`) and each assertion that is always true
/// (`E4020`), in a program that the type checker accepted.
pub(super) fn check(files: SourceFiles, checked: &TypecheckOutput) -> Vec<Diagnostic> {
    let program = files.program;
    let mut diagnostics = Vec::new();
    let graph = LazyCell::new(|| Graph::new(files, checked));
    let functions = program.items.iter().filter_map(|item| match item {
        // An own function with such a name is an assertion too, when it can panic.
        ir::Item::Function(func) if func.effects.iter().any(|it| it == "panic") => {
            Some((func.symbol, Assertion::of_name(&written(&func.name))?))
        }
        _ => None,
    });
    let assertions = functions.collect::<BTreeMap<_, _>>();
    let structs = program.items.iter().filter_map(|item| match item {
        ir::Item::Struct(def) => Some((def.name.as_str(), def)),
        _ => None,
    });
    let structs = structs.collect::<BTreeMap<_, _>>();
    for (index, item) in program.items.iter().enumerate() {
        let module = module_for_item(program, files.item_modules, index);
        if module.starts_with("std.") {
            continue;
        }
        let functions = match item {
            ir::Item::Function(func) => std::slice::from_ref(func),
            ir::Item::Impl(def) => &def.methods,
            _ => &[],
        };
        for func in functions {
            let file = files.of_item(index);
            let mut search = Search {
                assertions: &assertions,
                structs: &structs,
                graph: &graph,
                program,
                checked,
                env: Env::new([].into_iter(), program),
                part: Part::default(),
            };
            search.function(func);
            let found = search.part.always.into_iter();
            diagnostics.extend(found.map(|(span, always)| always.warning(file, span)));

            let Some(kind) = kind_of_test(func) else {
                continue;
            };
            if returns_result(func, &module, files) || tries_values(func) || has_limit(func) {
                continue;
            }
            if !graph.can_fail(&key(&module, &func.name)) {
                diagnostics.push(empty_test(kind, func, file));
            }
        }
    }
    diagnostics
}

/// `test` or `property`. A test with `#[should_panic]` checks that something panics, and an
/// overflow or an index can do this too.
fn kind_of_test(func: &ir::Function) -> Option<&'static str> {
    let has = |name: &str| func.attrs.iter().any(|attr| attr.name == name);
    match (has("property"), has("test") && !has("should_panic")) {
        (true, _) => Some("property"),
        (false, true) => Some("test"),
        (false, false) => None,
    }
}

/// Whether the test fails when it requests too much memory.
fn has_limit(func: &ir::Function) -> bool {
    func.attrs.iter().any(|attr| attr.name == ALLOCATION_LIMIT)
}

/// Whether `func` is a property that runs code with its values. An overflow or a wrong
/// index in that code makes the property fail, also without an assertion.
fn tries_values(func: &ir::Function) -> bool {
    fn runs_code(expr: &ir::Expr) -> bool {
        use BinOp::{Add, Div, Mod, Mul, Shl, Shr, Sub, Ushr};
        match &expr.kind {
            ir::ExprKind::Call { .. } => true,
            ir::ExprKind::Unary { op, .. } => *op == UnaryOp::Neg,
            ir::ExprKind::Binary { op, .. } => {
                matches!(op, Add | Sub | Mul | Div | Mod | Shl | Shr | Ushr)
            }
            _ => false,
        }
    }
    let mut found = false;
    for_each_expr(&func.body, &mut |expr| found |= runs_code(expr));
    kind_of_test(func) == Some("property") && !func.params.is_empty() && found
}

/// Whether `liyana test` looks at the result of the test: it knows `Result`, and the names that
/// the module of the test gives to one.
fn returns_result(func: &ir::Function, module: &str, files: SourceFiles) -> bool {
    let program = files.program;
    let head = |ty| {
        let name = program.types.type_name(ty)?;
        name.split('[').next()
    };
    let target_of = |name: &str| {
        let alias = encode_internal_type_alias(name);
        let mut items = program.items.iter().enumerate();
        items.find_map(|(index, item)| match item {
            ir::Item::Function(func) if func.name == alias => {
                let of_module = module_for_item(program, files.item_modules, index);
                (of_module == module).then_some(func.ret_type)
            }
            _ => None,
        })
    };
    let mut names = std::iter::successors(head(func.ret_type), |name| head(target_of(name)?));
    names.any(|name| name == "Result")
}

fn empty_test(kind: &str, func: &ir::Function, file: &str) -> Diagnostic {
    let name = &func.name;
    Diagnostic::warning(
        "E4019",
        format!("{kind} '{name}' checks nothing, so it does not see a wrong result"),
        file,
        head_of(func),
    )
    .with_help(
        "compare a result with the value that it must have, for example with `assert_eq`; a call \
         of a function with a contract is a check too, and so is a returned `Result`",
    )
}

/// Why an assertion is always true.
enum Always {
    Constants,
    SameValue,
    EachValue,
}

impl Always {
    fn warning(self, file: &str, span: Span) -> Diagnostic {
        let (message, help) = match self {
            Self::Constants => (
                "this assertion is about constants only, so it always passes",
                "call the code under test, and compare its result with the value that it must have",
            ),
            Self::SameValue => (
                "this assertion compares a value with itself, so it always passes",
                "compare the value with the one that it must have",
            ),
            Self::EachValue => (
                "this assertion is true for each value of its type, so it always passes",
                "write a condition that a wrong value breaks",
            ),
        };
        Diagnostic::warning("E4020", message, file, span).with_help(help)
    }
}

/// What one arm or branch has, or the whole function.
#[derive(Default)]
struct Part {
    /// The assertions that are always true.
    always: Vec<(Span, Always)>,
    /// Whether another assertion is there, or `unreachable()`.
    has_check: bool,
    /// The other functions that it calls.
    calls: Vec<ir::SymbolId>,
}

/// Finds the assertions of a function that are always true.
struct Search<'p, G> {
    assertions: &'p BTreeMap<ir::SymbolId, Assertion>,
    structs: &'p BTreeMap<&'p str, &'p ir::StructDef>,
    graph: &'p LazyCell<Graph<'p>, G>,
    program: &'p ir::Program,
    checked: &'p TypecheckOutput,
    /// The names in scope, with the limits of their types.
    env: Env<'p>,
    /// The part that the search is in.
    part: Part,
}

impl<'p, G: FnOnce() -> Graph<'p>> Search<'p, G> {
    fn function(&mut self, func: &ir::Function) {
        let mut has_assertion = false;
        for_each_expr(&func.body, &mut |expr| {
            has_assertion |= self.assertion(expr).is_some();
        });
        if !has_assertion {
            return;
        }
        for param in &func.params {
            let ty = self.program.types.type_name(param.ty).unwrap_or_default();
            let value = self.value_of(ty, 0);
            self.env.bind(&param.name, value, true);
        }
        self.block(&func.body);
    }

    /// The assertion that `expr` calls.
    fn assertion(&self, expr: &ir::Expr) -> Option<Assertion> {
        self.assertions.get(&self.called(expr)?).copied()
    }

    /// The function that `expr` calls.
    fn called(&self, expr: &ir::Expr) -> Option<ir::SymbolId> {
        let ir::ExprKind::Call { symbol, .. } = &expr.kind else {
            return None;
        };
        let of_call = self.checked.call_symbols.get(&expr.node);
        symbol.as_ref().or(of_call).copied()
    }

    /// What the type `name` says about a value. A struct can have parts with limits, at
    /// `depth` below the first one.
    fn value_of(&self, name: &str, depth: usize) -> Value {
        match self.structs.get(name).filter(|_| depth < MAX_DEPTH) {
            Some(def) => Value::of_fields(def.fields.iter().map(|field| {
                let ty = self.program.types.type_name(field.ty).unwrap_or_default();
                (field.name.clone(), self.value_of(ty, depth + 1))
            })),
            None => Value::of_type_name(name),
        }
    }

    fn block(&mut self, block: &ir::Block) {
        let scope = self.env.scope();
        for stmt in &block.stmts {
            match stmt {
                ir::Stmt::Let {
                    symbol,
                    name,
                    pattern,
                    expr,
                    ..
                } => {
                    self.expr(expr);
                    match pattern {
                        Some(pattern) => self.pattern(pattern),
                        None => {
                            let ty = self.checked.let_binding_types.get(symbol);
                            let value = ty.map_or(Value::Other, |ty| self.value_of(ty, 0));
                            self.env.bind(name, value, true);
                        }
                    }
                }
                ir::Stmt::Assign { expr, .. } | ir::Stmt::Expr { expr, .. } => self.expr(expr),
                ir::Stmt::Return { expr, .. } => {
                    if let Some(expr) = expr {
                        self.expr(expr);
                    }
                }
                ir::Stmt::Assert { expr, .. } => self.expr(expr),
            }
        }
        if let Some(tail) = &block.tail {
            self.expr(tail);
        }
        self.env.leave_scope(scope);
    }

    /// Nothing is known about the names of a pattern. They can hide others.
    fn pattern(&mut self, pattern: &ir::Pattern) {
        match &pattern.kind {
            ir::PatternKind::Var(name) => self.env.bind(name, Value::Other, true),
            ir::PatternKind::Binding { name, pattern } => {
                self.env.bind(name, Value::Other, true);
                self.pattern(pattern);
            }
            ir::PatternKind::Or { patterns } | ir::PatternKind::Variant { args: patterns, .. } => {
                patterns.iter().for_each(|it| self.pattern(it));
            }
            ir::PatternKind::Struct { fields, .. } => {
                fields.iter().for_each(|it| self.pattern(&it.pattern));
            }
            ir::PatternKind::Wildcard
            | ir::PatternKind::Int(..)
            | ir::PatternKind::Bool(_)
            | ir::PatternKind::Char(_)
            | ir::PatternKind::String(_)
            | ir::PatternKind::Unit
            | ir::PatternKind::Float(_)
            | ir::PatternKind::Range { .. } => {}
        }
    }

    fn expr(&mut self, expr: &ir::Expr) {
        let scope = self.env.scope();
        match &expr.kind {
            ir::ExprKind::Match {
                expr: matched,
                arms,
            } => {
                self.expr(matched);
                let mut parts = Vec::new();
                for arm in arms {
                    self.pattern(&arm.pattern);
                    if let Some(guard) = &arm.guard {
                        self.expr(guard);
                    }
                    parts.push(self.part_of(|search| search.expr(&arm.body)));
                    self.env.leave_scope(scope);
                }
                self.add_ways(parts);
                return;
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.expr(cond);
                let blocks = [then_block, else_block];
                let parts = blocks.map(|block| self.part_of(|search| search.block(block)));
                self.add_ways(parts.into());
                return;
            }
            ir::ExprKind::Closure { params, .. } => {
                for param in params {
                    self.env.bind(&param.name, Value::Other, true);
                }
            }
            ir::ExprKind::Call { callee, args, .. } => self.call(expr, callee, args),
            _ => {}
        }
        for_each_child(expr, &mut |child| match child {
            Child::Expr(expr) => self.expr(expr),
            Child::Block(block) => self.block(block),
        });
        self.env.leave_scope(scope);
    }

    fn call(&mut self, call: &ir::Expr, callee: &ir::Expr, args: &[ir::Expr]) {
        if let Some(condition) = self.asserted(call, args) {
            match self.always(&condition) {
                Some(always) => self.part.always.push((call.span, always)),
                None => self.part.has_check = true,
            }
            return;
        }
        match self.called(call) {
            Some(symbol) => self.part.calls.push(symbol),
            None => {
                let name = match &callee.kind {
                    ir::ExprKind::Var(name) => name,
                    _ => "",
                };
                self.part.has_check |= name == UNREACHABLE_BUILTIN;
            }
        }
    }

    /// What `visit` finds, apart from the rest of the function.
    fn part_of(&mut self, visit: impl FnOnce(&mut Self)) -> Part {
        let outer = std::mem::take(&mut self.part);
        visit(self);
        std::mem::replace(&mut self.part, outer)
    }

    /// Adds the arms or branches of one expression. `assert(true)` in one of them says that
    /// this is the right way, when the program can fail in another one.
    fn add_ways(&mut self, parts: Vec<Part>) {
        let is_needed = parts.iter().any(|part| !part.always.is_empty());
        let can_fail = |part: &Part| {
            let mut calls = part.calls.iter();
            is_needed && (part.has_check || calls.any(|it| self.graph.function_can_fail(*it)))
        };
        let can_fail = parts.iter().map(can_fail).collect::<Vec<_>>();
        let count = can_fail.iter().filter(|it| **it).count();
        for (part, can_fail) in parts.into_iter().zip(can_fail) {
            // No part except this one can fail.
            if count == usize::from(can_fail) {
                self.part.always.extend(part.always);
            }
            self.part.has_check |= part.has_check;
            self.part.calls.extend(part.calls);
        }
    }

    /// The condition that the call checks, when it is one of an assertion.
    fn asserted(&self, call: &ir::Expr, args: &[ir::Expr]) -> Option<ir::Expr> {
        let op = match self.assertion(call)? {
            Assertion::IsTrue => return args.first().cloned(),
            Assertion::Compares(op) => op,
        };
        let [lhs, rhs, ..] = args else {
            return None;
        };
        let mut condition = call.clone();
        condition.kind = ir::ExprKind::Binary {
            op,
            lhs: Box::new(lhs.clone()),
            rhs: Box::new(rhs.clone()),
        };
        Some(condition)
    }

    /// Why `condition` is always true, if it is.
    fn always(&self, condition: &ir::Expr) -> Option<Always> {
        let no_names = &mut |_: &ir::Expr| ConstLookup::Unknown;
        match eval_expr(condition, None, no_names) {
            Ok(Some(ConstValue::Bool(true))) => return Some(Always::Constants),
            Ok(Some(ConstValue::Bool(false))) => return None,
            _ => {}
        }
        if self.env.clone().verdict(condition) != ProofState::True {
            return None;
        }
        let compares_same = match &condition.kind {
            ir::ExprKind::Binary { op, lhs, rhs } => op.is_comparison() && is_same_value(lhs, rhs),
            _ => false,
        };
        Some(match compares_same {
            true => Always::SameValue,
            false => Always::EachValue,
        })
    }
}

/// The functions that a test can reach.
struct Graph<'p> {
    checked: &'p TypecheckOutput,
    /// The functions and methods, by the name that the call graph has for them.
    functions: BTreeMap<String, &'p ir::Function>,
    /// These names, by function.
    names: BTreeMap<ir::SymbolId, String>,
    /// What runs without a call in the body: `==` of a type, or a function used as a value.
    indirect: BTreeMap<&'p str, Vec<&'p str>>,
    /// The methods that a call through a bound or on a `dyn` value can run, by caller.
    of_traits: BTreeMap<&'p str, Vec<&'p str>>,
    /// The types whose values have a condition that says something.
    conditions: BTreeSet<&'p str>,
    program: &'p ir::Program,
}

impl<'p> Graph<'p> {
    fn new(files: SourceFiles<'p>, checked: &'p TypecheckOutput) -> Self {
        let program = files.program;
        let mut functions = BTreeMap::new();
        let mut names = BTreeMap::new();
        let mut conditions = BTreeSet::new();
        for (index, item) in program.items.iter().enumerate() {
            let module = module_for_item(program, files.item_modules, index);
            let mut add = |func: &'p ir::Function| {
                names.insert(func.symbol, key(&module, &func.name));
                functions.insert(key(&module, &func.name), func);
            };
            match item {
                ir::Item::Function(func) => add(func),
                ir::Item::Impl(def) => def.methods.iter().for_each(add),
                ir::Item::Struct(def) => {
                    let condition = def.invariant.as_ref();
                    let says = |it| prove_invariant(&def.fields, it, program) != ProofState::True;
                    if condition.is_some_and(says) {
                        conditions.insert(def.name.as_str());
                    }
                }
                ir::Item::Enum(_) | ir::Item::Trait(_) | ir::Item::Effect(_) => {}
            }
        }
        let mut indirect: BTreeMap<_, Vec<_>> = BTreeMap::new();
        let mut of_traits: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for used in &checked.indirect_uses {
            let (caller, callee) = (used.caller.as_str(), used.callee.as_str());
            match used.kind {
                IndirectUseKind::Implicit | IndirectUseKind::Value => {
                    indirect.entry(caller).or_default().push(callee);
                }
                IndirectUseKind::TraitMethod => {
                    let method = callee.rsplit("::").next().unwrap_or(callee);
                    of_traits.entry(caller).or_default().push(method);
                }
            }
        }
        Self {
            checked,
            functions,
            names,
            indirect,
            of_traits,
            conditions,
            program,
        }
    }

    fn function_can_fail(&self, function: ir::SymbolId) -> bool {
        let name = self.names.get(&function);
        name.is_some_and(|name| self.can_fail(name))
    }

    /// Whether the function `test`, or one that it reaches, can say that something is wrong:
    /// with a panic, a contract, a type that has a condition, or in C code.
    fn can_fail(&self, test: &str) -> bool {
        let mut reached = BTreeSet::from([test]);
        let mut open = vec![test];
        while let Some(name) = open.pop() {
            // The compiler itself has the functions that are not in the program, as `panic`.
            let func = self.functions.get(name);
            if func.is_none_or(|func| self.checks_something(func)) {
                return true;
            }
            let calls = self.checked.call_graph.get(name).into_iter().flatten();
            let calls = calls.map(String::as_str);
            let indirect = self.indirect.get(name).into_iter().flatten().copied();
            let of_traits = self.of_traits.get(name).into_iter().flatten();
            let methods = of_traits.flat_map(|method| self.methods_with_name(method));
            for next in calls.chain(indirect).chain(methods) {
                if reached.insert(next) {
                    open.push(next);
                }
            }
        }
        false
    }

    /// Each of them can be the one that runs, and the contract of the trait has the name too.
    fn methods_with_name<'g>(&'g self, method: &'g str) -> impl Iterator<Item = &'g str> {
        let names = self.functions.keys().map(String::as_str);
        names.filter(move |name| name.rsplit("::").next() == Some(method))
    }

    /// The effect `panic` alone says nothing: each test has it in `liyana test`.
    fn checks_something(&self, func: &ir::Function) -> bool {
        // The program can end in each of them.
        let panics = func.is_intrinsic && func.effects.iter().any(|it| it == "panic");
        let has_assertion =
            { func.body.stmts.iter() }.any(|it| matches!(it, ir::Stmt::Assert { .. }));
        if func.is_extern || func.name == EXIT || panics || has_assertion {
            return true;
        }
        says_something(func, self.program) || makes_value_of(&func.body, &self.conditions)
    }
}

/// Whether the body makes a value of one of the `types`.
fn makes_value_of(block: &ir::Block, types: &BTreeSet<&str>) -> bool {
    let mut found = false;
    for_each_expr(block, &mut |expr| {
        let made = match &expr.kind {
            ir::ExprKind::StructInit { name, .. } => Some(name),
            ir::ExprKind::Call { callee, .. } => match &callee.kind {
                ir::ExprKind::Var(name) => Some(name),
                _ => None,
            },
            _ => None,
        };
        found |= made.is_some_and(|name| types.contains(name.as_str()));
    });
    found
}

/// Calls `f` for each expression in `block`.
fn for_each_expr(block: &ir::Block, f: &mut dyn FnMut(&ir::Expr)) {
    fn visit(expr: &ir::Expr, f: &mut dyn FnMut(&ir::Expr)) {
        f(expr);
        for_each_child(expr, &mut |child| match child {
            Child::Expr(expr) => visit(expr, f),
            Child::Block(block) => for_each_expr(block, f),
        });
    }
    for stmt in &block.stmts {
        match stmt {
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Assign { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. }
            | ir::Stmt::Return {
                expr: Some(expr), ..
            } => visit(expr, f),
            ir::Stmt::Return { expr: None, .. } => {}
        }
    }
    if let Some(tail) = &block.tail {
        visit(tail, f);
    }
}

/// `module::name`, as the call graph has it.
fn key(module: &str, name: &str) -> String {
    match module {
        ROOT_MODULE => name.to_string(),
        _ => format!("{module}::{name}"),
    }
}
