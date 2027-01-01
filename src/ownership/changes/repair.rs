//! The repair of a hidden change (`E1378`) that keeps what the program does.
//!
//! The parameter becomes a `RefMut` (`&mut self` for a method), its uses in the body get
//! a `*` where they need the value, and each call lends a place with `&mut`. The
//! variable at the call gets `let mut` when it has none.
//!
//! A program can also have the change by mistake. So the repair is no safe fix: `liyana diag
//! apply-fixes` leaves it out. `liyana migrate` makes it, because old code should go on
//! doing what it did.
//!
//! Some callers have no place to lend, such as the result of a call or a name from a
//! pattern. The function then stays as it is, with an [`Obstacle`].

use super::*;
use crate::diagnostics::{Confidence, SuggestedFix};

/// The replacement of a part of a file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Edit {
    pub file: String,
    pub start: usize,
    pub end: usize,
    /// A new statement stands before another edit at the same place.
    pub is_statement: std::cmp::Reverse<bool>,
    pub replacement: String,
}

/// A parameter with a change that the signature does not show.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct HiddenChange {
    pub file: String,
    /// Where the declaration of the parameter starts.
    pub start: usize,
    pub function: String,
    pub parameter: String,
}

/// Why the repair leaves a parameter as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Obstacle {
    pub file: String,
    pub start: usize,
    pub reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct Repair {
    pub edits: BTreeSet<Edit>,
    /// The parameters that change with the edits, callers before the functions they call.
    /// The parameters of one set belong to the same method of a trait.
    pub lent: Vec<BTreeSet<HiddenChange>>,
    pub left: BTreeMap<HiddenChange, Obstacle>,
}

/// What the repair must not do.
pub struct Limits<'l> {
    /// Why a parameter has to stay as it is.
    pub refuse: &'l dyn Fn(&HiddenChange) -> Option<Obstacle>,
    pub can_edit: &'l dyn Fn(&str) -> bool,
}

/// The repair of the hidden changes in a program without other errors.
pub fn lend_changed_parameters(
    program: &ir::Program,
    checked: &TypecheckOutput,
    file: &str,
    item_modules: Option<&[Option<Vec<String>>]>,
    module_files: Option<&BTreeMap<String, String>>,
    sources: &Sources,
    limits: &Limits,
) -> Repair {
    let mut analysis = Analysis::new(program, checked, file, item_modules, module_files);
    analysis.sources = Some(sources);
    analysis.solve_summaries();
    let mut search = Search::new(&analysis, program, checked);
    search.solve();
    let hidden = search.hidden_params();
    let mut lent = BTreeMap::new();
    let mut left = BTreeMap::new();
    for param in &hidden {
        let name = search.name_of(*param);
        let group = search.group_of(*param);
        let refused = group
            .iter()
            .find_map(|param| (limits.refuse)(&search.name_of(*param)));
        match refused {
            Some(obstacle) => {
                left.insert(name, obstacle);
            }
            None => {
                lent.insert(*param, group);
            }
        }
    }
    let order = analysis.call_order();
    loop {
        let changed: BTreeSet<ParamOf> = lent.values().flatten().copied().collect();
        let mut writer = Writer::new(&search, &hidden, &changed);
        writer.run();
        for (param, edit) in &writer.edits {
            if !(limits.can_edit)(&edit.file) {
                let reason = "the file is not in this folder".to_string();
                let obstacle = Obstacle {
                    file: edit.file.clone(),
                    start: edit.start,
                    reason,
                };
                writer.obstacles.entry(*param).or_insert(obstacle);
            }
        }
        if writer.obstacles.is_empty() {
            let mut groups: Vec<_> = lent.into_iter().collect();
            groups.sort_by_key(|((function, _), _)| std::cmp::Reverse(order.group_of(*function)));
            let mut lent = Vec::new();
            for (_, group) in groups {
                let group = group.intersection(&hidden).map(|it| search.name_of(*it));
                let group: BTreeSet<_> = group.collect();
                if !lent.contains(&group) {
                    lent.push(group);
                }
            }
            return Repair {
                edits: writer.edits.into_iter().map(|(_, edit)| edit).collect(),
                lent,
                left,
            };
        }
        lent.retain(|param, group| {
            let found = group.iter().find_map(|param| writer.obstacles.get(param));
            if let Some(obstacle) = found {
                left.insert(search.name_of(*param), obstacle.clone());
            }
            found.is_none()
        });
    }
}

/// `error` with the edits in the function itself. The calls get an error of their own.
pub(super) fn with_fix(
    mut error: Diagnostic,
    search: &Search,
    hidden: &BTreeSet<ParamOf>,
    param: ParamOf,
) -> Diagnostic {
    // The method of a trait has more than one declaration.
    if search.group_of(param).len() > 1 {
        return error;
    }
    let mut writer = Writer::new(search, hidden, hidden);
    writer.signature(param);
    writer.function(param.0);
    if writer.obstacles.contains_key(&param) {
        return error;
    }
    let name = search.name_of(param);
    let message = match name.parameter.as_str() {
        "self" => format!("let '{}' change its receiver", name.function),
        parameter => format!("lend '{parameter}' to '{}'", name.function),
    };
    let edits = (writer.edits.into_iter()).filter(|(of, _)| *of == param);
    let fixes = edits.map(|(_, edit)| SuggestedFix {
        message: message.clone(),
        replacement: Some(edit.replacement),
        start: Some(edit.start),
        end: Some(edit.end),
        confidence: Confidence::Certain,
    });
    error.suggested_fixes.extend(fixes);
    error
}

impl Search<'_, '_> {
    fn name_of(&self, (function, param): ParamOf) -> HiddenChange {
        let info = &self.analysis.functions[&function];
        let declared = &info.func.params[param];
        HiddenChange {
            file: info.file.clone(),
            start: declared.span.start,
            function: shown_string(info.func.name.clone()),
            parameter: declared.name.clone(),
        }
    }

    /// The parameters that have the same type: those of the default body and of all
    /// implementations of a trait method, or only the parameter itself.
    fn group_of(&self, (function, param): ParamOf) -> BTreeSet<ParamOf> {
        let mut group = BTreeSet::from([(function, param)]);
        for (_, method) in self.declarations_in_traits(function) {
            let implementations = self.analysis.trait_methods[&method.symbol].iter();
            group.extend(implementations.map(|it| (*it, param)));
            let functions = self.analysis.functions.values().map(|info| info.func);
            let bodies = functions.filter(|func| self.is_body_of(func, method));
            group.extend(bodies.map(|func| (func.symbol, param)));
        }
        group
    }

    /// The trait methods that `function` belongs to, with the index of the trait.
    fn declarations_in_traits(
        &self,
        function: ir::SymbolId,
    ) -> impl Iterator<Item = (usize, &ir::Function)> {
        let func = self.analysis.functions[&function].func;
        let items = self.program.items.iter().enumerate();
        let methods = items.flat_map(|(index, item)| {
            let methods = match item {
                ir::Item::Trait(def) => def.methods.as_slice(),
                _ => &[],
            };
            methods.iter().map(move |method| (index, method))
        });
        methods.filter(move |(_, method)| {
            self.analysis.trait_methods[&method.symbol].contains(&function)
                || self.is_body_of(func, method)
        })
    }

    /// Whether `func` has the default body or the contract of the trait method.
    fn is_body_of(&self, func: &ir::Function, method: &ir::Function) -> bool {
        func.default_method.is_function_of_trait()
            && func.span == method.span
            && method_name(&func.name) == method_name(&method.name)
    }
}

/// What the code around an expression does with its value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    /// It needs the value, so a reference gets a `*`.
    Value,
    /// Like `Value`, and an operator follows that binds more than the `*`.
    Operand,
    /// It reads a part or calls a method, which a reference has too.
    Part,
}

#[derive(Debug, Clone, Copy)]
enum Binding {
    Param(usize),
    Let {
        span: Span,
        mutable: bool,
    },
    /// A name from a pattern, or a parameter of a closure.
    Pattern,
    /// A variable from outside of the closure around the code.
    Captured(ParamOrOther),
}

#[derive(Debug, Clone, Copy)]
enum ParamOrOther {
    Param(usize),
    Other,
}

struct Writer<'w, 's, 'a> {
    search: &'w Search<'s, 'a>,
    analysis: &'s Analysis<'a>,
    hidden: &'w BTreeSet<ParamOf>,
    /// The parameters that get a `RefMut`.
    changed: &'w BTreeSet<ParamOf>,
    /// Each edit with the parameter that needs it.
    edits: BTreeSet<(ParamOf, Edit)>,
    obstacles: BTreeMap<ParamOf, Obstacle>,
    texts: BTreeMap<String, String>,
    // ---- the function that the walk is in ----
    function: ir::SymbolId,
    file: String,
    /// Where the body gets a new first statement.
    body_start: usize,
    /// The scopes, with the type of each name.
    scopes: Vec<BTreeMap<String, (Binding, String)>>,
}

impl<'w, 's, 'a> Writer<'w, 's, 'a> {
    fn new(
        search: &'w Search<'s, 'a>,
        hidden: &'w BTreeSet<ParamOf>,
        changed: &'w BTreeSet<ParamOf>,
    ) -> Self {
        Writer {
            search,
            analysis: search.analysis,
            hidden,
            changed,
            edits: BTreeSet::new(),
            obstacles: BTreeMap::new(),
            texts: BTreeMap::new(),
            function: ir::SymbolId(0),
            file: String::new(),
            body_start: 0,
            scopes: Vec::new(),
        }
    }

    fn run(&mut self) {
        for param in self.changed {
            self.signature(*param);
            self.declaration_in_trait(*param);
        }
        for (symbol, info) in &self.analysis.functions {
            let is_written = info.func.default_method != ir::DefaultMethod::Inherited;
            if is_written && !info.func.is_intrinsic && !info.func.is_extern {
                self.function(*symbol);
            }
        }
        // An invariant has no place to lend.
        for (index, item) in self.search.program.items.iter().enumerate() {
            let ir::Item::Struct(def) = item else {
                continue;
            };
            if let Some(clause) = &def.invariant {
                self.file = self.analysis.files_of_items[&index].clone();
                let fields = def.fields.iter();
                let fields = fields.map(|field| {
                    let ty = self.analysis.type_of_id(field.ty);
                    (field.name.clone(), (Binding::Pattern, ty))
                });
                self.scopes = vec![fields.collect()];
                self.visit(clause, Want::Value);
            }
        }
    }

    // ---- edits ----

    fn text(&mut self, file: &str) -> &str {
        if !self.texts.contains_key(file) {
            let sources = self.analysis.sources.expect("the text of the files");
            let text = crate::package_loader::source_text(sources, file).unwrap_or_default();
            self.texts.insert(file.to_string(), text);
        }
        &self.texts[file]
    }

    fn slice(&mut self, file: &str, start: usize, end: usize) -> String {
        let text = self.text(file).get(start..end);
        text.unwrap_or_default().to_string()
    }

    fn replace(&mut self, of: ParamOf, start: usize, end: usize, replacement: &str) {
        let edit = Edit {
            file: self.file.clone(),
            start,
            end,
            is_statement: std::cmp::Reverse(replacement.starts_with("let mut ")),
            replacement: replacement.to_string(),
        };
        self.edits.insert((of, edit));
    }

    fn insert(&mut self, of: ParamOf, at: usize, text: &str) {
        self.replace(of, at, at, text);
    }

    fn block(&mut self, of: ParamOf, at: Span, reason: impl Into<String>) {
        let obstacle = Obstacle {
            file: self.file.clone(),
            start: at.start,
            reason: reason.into(),
        };
        self.obstacles.entry(of).or_insert(obstacle);
    }

    fn signature(&mut self, of: ParamOf) {
        let info = &self.analysis.functions[&of.0];
        // An `impl` that leaves the method out has no text for it.
        if info.func.default_method != ir::DefaultMethod::Inherited {
            self.file = info.file.clone();
            self.declared(of, &info.func.params[of.1]);
        }
    }

    /// The declaration in the trait, when `of` belongs to one of its implementations.
    fn declaration_in_trait(&mut self, of: ParamOf) {
        for (index, method) in self.search.declarations_in_traits(of.0) {
            let Some(param) = method.params.get(of.1) else {
                continue;
            };
            self.file = self.analysis.files_of_items[&index].clone();
            let mut dyn_calls = self.search.program.dyn_calls.values();
            if param.name == "self" && dyn_calls.any(|called| *called == method.symbol) {
                let reason = "a trait for `dyn` values cannot have `&mut self`";
                self.block(of, param.span, reason);
            }
            self.declared(of, param);
        }
    }

    fn declared(&mut self, of: ParamOf, param: &ir::Param) {
        let Span { start, end } = param.span;
        let file = self.file.clone();
        let text = self.slice(&file, start, end);
        if param.name == "self" {
            match self.is_ref(&self.analysis.type_of_id(param.ty)) {
                true => self.block(of, param.span, "the receiver is a `Ref`"),
                false => self.replace(of, start, end, "&mut self"),
            }
            return;
        }
        let Some(colon) = text.find(':') else {
            self.block(of, param.span, "the parameter has no type of its own");
            return;
        };
        let spaces = text[colon + 1..].len() - text[colon + 1..].trim_start().len();
        let ty = start + colon + 1 + spaces;
        if self.is_ref(&self.analysis.type_of_id(param.ty)) {
            match text[ty - start..].starts_with("Ref[") {
                true => self.insert(of, ty + "Ref".len(), "Mut"),
                false => self.block(of, param.span, "its type has another name for a `Ref`"),
            }
        } else {
            self.insert(of, ty, "RefMut[");
            self.insert(of, end, "]");
        }
    }

    // ---- names and types ----

    fn is_ref(&self, ty: &str) -> bool {
        short_name(&self.analysis.expand(ty)) == "Ref"
    }

    fn is_ref_mut(&self, ty: &str) -> bool {
        short_name(&self.analysis.expand(ty)) == "RefMut"
    }

    fn lookup(&self, name: &str) -> Option<&(Binding, String)> {
        self.scopes.iter().rev().find_map(|scope| scope.get(name))
    }

    fn type_of(&self, expr: &ir::Expr) -> String {
        let type_of = |name: &str| self.lookup(name).map(|(_, ty)| ty.clone());
        self.analysis.expr_type(expr, &type_of)
    }

    fn bind(&mut self, name: &str, binding: Binding, ty: String) {
        let scope = self.scopes.last_mut().expect("open scope");
        scope.insert(name.to_string(), (binding, ty));
    }

    fn bind_pattern(&mut self, pattern: &ir::Pattern) {
        match &pattern.kind {
            ir::PatternKind::Var(name) => self.bind(name, Binding::Pattern, String::new()),
            ir::PatternKind::Binding { name, pattern } => {
                self.bind(name, Binding::Pattern, String::new());
                self.bind_pattern(pattern);
            }
            ir::PatternKind::Or { patterns } | ir::PatternKind::Variant { args: patterns, .. } => {
                patterns.iter().for_each(|it| self.bind_pattern(it));
            }
            ir::PatternKind::Struct { fields, .. } => {
                fields.iter().for_each(|it| self.bind_pattern(&it.pattern));
            }
            _ => {}
        }
    }

    // ---- the walk ----

    fn function(&mut self, symbol: ir::SymbolId) {
        let info = &self.analysis.functions[&symbol];
        let func = info.func;
        self.function = symbol;
        self.file = info.file.clone();
        self.body_start = match (func.body.stmts.first(), &func.body.tail) {
            (Some(stmt), _) => stmt.span().start,
            (None, Some(tail)) => tail.span.start,
            (None, None) => func.body.span.start,
        };
        let params = func.params.iter().enumerate();
        let params = params.map(|(index, param)| {
            let ty = self.analysis.type_of_id(param.ty);
            (param.name.clone(), (Binding::Param(index), ty))
        });
        self.scopes = vec![params.collect()];
        for clause in self.search.program.own_clauses(func) {
            self.visit(clause, Want::Value);
        }
        self.visit_block(&func.body);
    }

    fn visit_block(&mut self, block: &ir::Block) {
        self.scopes.push(BTreeMap::new());
        for stmt in &block.stmts {
            match stmt {
                ir::Stmt::Let {
                    name,
                    mutable,
                    ty,
                    expr,
                    span,
                    ..
                } => {
                    self.visit(expr, Want::Value);
                    let declared = ty.map(|ty| self.analysis.type_of_id(ty));
                    let declared = declared.filter(|ty| !ty.contains("<?>"));
                    let ty = declared.unwrap_or_else(|| self.type_of(expr));
                    let from_pattern = ir::place_steps(expr).last().is_some_and(|root| {
                        matches!(&root.kind, ir::ExprKind::Var(name) if is_destructured_temporary(name))
                    });
                    let binding = match from_pattern {
                        true => Binding::Pattern,
                        false => Binding::Let {
                            span: *span,
                            mutable: *mutable,
                        },
                    };
                    self.bind(name, binding, ty);
                }
                ir::Stmt::Assign { expr, .. }
                | ir::Stmt::Expr { expr, .. }
                | ir::Stmt::Assert { expr, .. } => self.visit(expr, Want::Value),
                ir::Stmt::Return { expr, .. } => {
                    if let Some(expr) = expr {
                        self.visit(expr, Want::Value);
                    }
                }
            }
        }
        if let Some(tail) = &block.tail {
            self.visit(tail, Want::Value);
        }
        self.scopes.pop();
    }

    fn visit(&mut self, expr: &ir::Expr, want: Want) {
        if let Some((collection, index)) = ir::element_read(expr) {
            self.visit(collection, Want::Part);
            self.visit(index, Want::Value);
            return;
        }
        match &expr.kind {
            ir::ExprKind::Var(name) => self.variable(expr, name, want),
            ir::ExprKind::FieldAccess { base, .. } => self.visit(base, Want::Part),
            ir::ExprKind::Call {
                callee,
                args,
                symbol,
                ..
            } => self.call(expr, callee, args, *symbol),
            ir::ExprKind::Closure { params, body, .. } => self.closure(params, body),
            ir::ExprKind::Match { expr, arms } => {
                self.visit(expr, Want::Value);
                for arm in arms {
                    self.scopes.push(BTreeMap::new());
                    self.bind_pattern(&arm.pattern);
                    if let Some(guard) = &arm.guard {
                        self.visit(guard, Want::Value);
                    }
                    self.visit(&arm.body, Want::Value);
                    self.scopes.pop();
                }
            }
            ir::ExprKind::Try { expr } => self.visit(expr, Want::Operand),
            ir::ExprKind::StructInit { fields, .. } => {
                for (field, value, _) in fields {
                    let is_short = matches!(&value.kind, ir::ExprKind::Var(name) if name == field)
                        && self.has_no_name_before(value.span.start);
                    let before = self.edits.len();
                    self.visit(value, Want::Value);
                    if is_short && self.edits.len() > before {
                        self.name_the_field(field, value.span.start);
                    }
                }
            }
            ir::ExprKind::If { cond, .. } | ir::ExprKind::While { cond, .. } => {
                self.visit(cond, Want::Value);
                let blocks = ir::blocks_of(expr);
                blocks.into_iter().for_each(|it| self.visit_block(it));
            }
            ir::ExprKind::Loop { body, .. }
            | ir::ExprKind::UnsafeBlock { block: body }
            | ir::ExprKind::Block { block: body } => self.visit_block(body),
            ir::ExprKind::TemplateLiteral { args, .. } => {
                args.iter().for_each(|arg| self.visit(arg, Want::Value));
            }
            ir::ExprKind::Break { expr: value, .. } | ir::ExprKind::Return { expr: value } => {
                if let Some(value) = value {
                    self.visit(value, Want::Value);
                }
            }
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.visit(lhs, Want::Value);
                self.visit(rhs, Want::Value);
            }
            ir::ExprKind::Unary { expr, .. } | ir::ExprKind::Borrow { expr, .. } => {
                self.visit(expr, Want::Value);
            }
            ir::ExprKind::Await { expr } => self.visit(expr, Want::Operand),
            ir::ExprKind::Int(..)
            | ir::ExprKind::Float(..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit
            | ir::ExprKind::Continue { .. } => {}
        }
    }

    /// Whether no `field:` stands before the value at `start`, as in `Shop { stock }`.
    fn has_no_name_before(&mut self, start: usize) -> bool {
        let file = self.file.clone();
        let before = self.slice(&file, 0, start);
        !before.trim_end().ends_with(':')
    }

    fn name_the_field(&mut self, field: &str, start: usize) {
        let file = self.file.clone();
        let of_value = |edit: &Edit| edit.file == file && edit.start == start;
        let edits: Vec<_> = (self.edits.iter())
            .filter(|(_, edit)| of_value(edit))
            .cloned()
            .collect();
        for (of, mut edit) in edits {
            self.edits.remove(&(of, edit.clone()));
            edit.replacement = format!("{field}: {}", edit.replacement);
            self.edits.insert((of, edit));
        }
    }

    fn variable(&mut self, expr: &ir::Expr, name: &str, want: Want) {
        match self.lookup(name).map(|(binding, _)| *binding) {
            Some(Binding::Param(param)) if self.changed.contains(&(self.function, param)) => {
                let of = (self.function, param);
                if name == "self" || want == Want::Part {
                    return;
                }
                let func = self.analysis.functions[&self.function].func;
                let was_ref = self.is_ref(&self.analysis.type_of_id(func.params[param].ty));
                match (was_ref, want) {
                    (true, _) => self.insert(of, expr.span.start, "&*"),
                    (false, Want::Operand) => {
                        self.insert(of, expr.span.start, "(*");
                        self.insert(of, expr.span.end, ")");
                    }
                    (false, _) => self.insert(of, expr.span.start, "*"),
                }
            }
            Some(Binding::Captured(ParamOrOther::Param(param)))
                if self.changed.contains(&(self.function, param)) =>
            {
                let reason = format!("a closure captures '{name}'");
                self.block((self.function, param), expr.span, reason);
            }
            Some(_) => {}
            None => {
                let symbols = self.search.program.value_symbols.get(&expr.node);
                let function = symbols.copied();
                let changed = self.changed.iter().filter(|it| Some(it.0) == function);
                for of in changed.copied().collect::<Vec<_>>() {
                    self.block(of, expr.span, "the function is a value here");
                }
            }
        }
    }

    fn closure(&mut self, params: &[ir::ClosureParam], body: &ir::Block) {
        let mut names = BTreeMap::new();
        for scope in &self.scopes {
            for (name, (binding, ty)) in scope {
                let captured = match binding {
                    Binding::Param(param) | Binding::Captured(ParamOrOther::Param(param)) => {
                        ParamOrOther::Param(*param)
                    }
                    _ => ParamOrOther::Other,
                };
                names.insert(name.clone(), (Binding::Captured(captured), ty.clone()));
            }
        }
        for param in params {
            let ty = param.ty.map(|ty| self.analysis.type_of_id(ty));
            let binding = (Binding::Pattern, ty.unwrap_or_default());
            names.insert(param.name.clone(), binding);
        }
        let outside = std::mem::replace(&mut self.scopes, vec![names]);
        self.visit_block(body);
        self.scopes = outside;
    }

    fn call(
        &mut self,
        expr: &ir::Expr,
        callee: &ir::Expr,
        args: &[ir::Expr],
        symbol: Option<ir::SymbolId>,
    ) {
        let called =
            self.search
                .called(expr, symbol, &|name| self.lookup(name).is_some(), &|expr| {
                    self.type_of(expr)
                });
        let (targets, operands) = match called {
            Called::Value => {
                self.visit(callee, Want::Part);
                args.iter().for_each(|arg| self.visit(arg, Want::Value));
                return;
            }
            Called::Variant => {
                args.iter().for_each(|arg| self.visit(arg, Want::Value));
                return;
            }
            Called::Functions { targets, operands } => (targets, operands),
        };
        for (index, operand) in operands.into_iter().enumerate() {
            let lent = targets.iter().map(|target| (*target, index));
            let lent = lent
                .filter(|of| self.changed.contains(of))
                .collect::<Vec<_>>();
            if let Some(first) = lent.first() {
                self.lend(operand, *first);
                continue;
            }
            // The receiver of `m.size()` starts where the call starts.
            let is_receiver = index == 0 && operand.span.start == expr.span.start;
            let want = match is_receiver {
                true => Want::Part,
                false => Want::Value,
            };
            self.visit(operand, want);
        }
    }

    /// The function `of` takes a `RefMut` now, so the call lends a place to it.
    fn lend(&mut self, operand: &ir::Expr, of: ParamOf) {
        let declared = &self.analysis.functions[&of.0].func.params[of.1];
        let start = operand.span.start;
        if declared.name == "self" {
            match &operand.kind {
                ir::ExprKind::Borrow { .. } => {
                    self.block(of, operand.span, "the call names its receiver with a `&`")
                }
                _ => {
                    self.need_mutable(operand, of);
                    self.visit(operand, Want::Part);
                }
            }
            return;
        }
        let was_ref = self.is_ref(&self.analysis.type_of_id(declared.ty));
        match &operand.kind {
            ir::ExprKind::Borrow {
                mutable: false,
                expr: place,
            } if was_ref => {
                match self.is_changed_param(place) {
                    // `&stock` was a reference to the parameter, which now is one.
                    true => self.replace(of, start, start + 1, ""),
                    false => {
                        self.insert(of, start + 1, "mut ");
                        self.need_mutable(place, of);
                    }
                }
                self.visit(place, Want::Part);
            }
            _ if self.is_changed_param(operand) => {}
            _ if self.is_ref_mut(&self.type_of(operand)) => self.visit(operand, Want::Part),
            _ if was_ref => {
                self.block(
                    of,
                    operand.span,
                    "the caller has a `Ref`, which it cannot lend with `&mut`",
                );
            }
            _ if self.root_of(operand).is_some() => {
                self.insert(of, start, "&mut ");
                self.need_mutable(operand, of);
                self.visit(operand, Want::Part);
            }
            _ => self.block(
                of,
                operand.span,
                "the argument has no name, so there is no place to lend",
            ),
        }
    }

    /// Whether `expr` is a parameter that is a `RefMut` now.
    fn is_changed_param(&self, expr: &ir::Expr) -> bool {
        let ir::ExprKind::Var(name) = &expr.kind else {
            return false;
        };
        let binding = self.lookup(name).map(|(binding, _)| *binding);
        name != "self"
            && matches!(binding, Some(Binding::Param(param))
                if self.changed.contains(&(self.function, param)))
    }

    fn root_of(&self, place: &ir::Expr) -> Option<(String, Binding)> {
        let ir::ExprKind::Var(name) = &ir::place_steps(place).last()?.kind else {
            return None;
        };
        let binding = self.lookup(name)?.0;
        Some((name.clone(), binding))
    }

    /// The variable of `place` can lend it with `&mut`, if necessary after an edit.
    fn need_mutable(&mut self, place: &ir::Expr, of: ParamOf) {
        let Some((name, binding)) = self.root_of(place) else {
            self.block(
                of,
                place.span,
                "the value has no name, so there is no place to lend",
            );
            return;
        };
        let own = match binding {
            Binding::Param(param) => Some((self.function, param)),
            _ => None,
        };
        if own.is_some_and(|own| self.changed.contains(&own)) {
            return;
        }
        for step in ir::place_steps(place) {
            let ty = self.type_of(step);
            // What is behind a `RefMut` can change, and its variable stays the same.
            if self.is_ref_mut(&ty) {
                return;
            }
            if self.is_ref(&ty) {
                let reason = format!("'{name}' has a `Ref`, which it cannot lend with `&mut`");
                self.block(of, place.span, reason);
                return;
            }
        }
        match binding {
            Binding::Let { mutable: true, .. } => {}
            Binding::Let { span, .. } => {
                let file = self.file.clone();
                let at = span.start + "let ".len();
                match self.slice(&file, span.start, at).as_str() {
                    "let " => self.insert(of, at, "mut "),
                    _ => self.block(of, place.span, format!("'{name}' is no `let mut` variable")),
                }
            }
            Binding::Param(param) => {
                let declared = &self.analysis.functions[&self.function].func.params[param];
                if declared.mutable_receiver {
                    return;
                }
                if self.hidden.contains(&(self.function, param)) {
                    let function = &self.analysis.functions[&self.function].func.name;
                    let reason = format!("'{function}' has to change its parameter '{name}' first");
                    self.block(of, place.span, reason);
                } else if name == "self" {
                    let reason = "a method with `self` cannot lend it with `&mut`";
                    self.block(of, place.span, reason);
                } else {
                    let line = self.new_line_before_body();
                    let text = format!("let mut {name} = {name};{line}");
                    self.insert(of, self.body_start, &text);
                }
            }
            Binding::Pattern => {
                let reason = format!("'{name}' is the name of a pattern, which cannot be `mut`");
                self.block(of, place.span, reason);
            }
            Binding::Captured(_) => {
                let reason = format!("a closure cannot lend '{name}', which it captured");
                self.block(of, place.span, reason);
            }
        }
    }

    /// What stands between the first statement of the body and a new one before it.
    fn new_line_before_body(&mut self) -> String {
        let (file, start) = (self.file.clone(), self.body_start);
        let before = self.slice(&file, 0, start);
        let line = before.rsplit('\n').next().unwrap_or_default();
        match line.trim().is_empty() {
            true => format!("\n{line}"),
            false => " ".to_string(),
        }
    }
}
