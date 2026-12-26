//! Which functions of a program can do something else than in another version of it.
//!
//! Each function, type and constant gets a text without places, comments and the names of
//! its local variables. Two versions with the same text do the same, as long as all that
//! they name does. So a change reaches each definition that names the changed one, or names
//! something that does. Where the program does not say which definition a name means, all of
//! this name count.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;

use crate::ast::{self, decode_internal_const, BinOp};
use crate::core_traits::CoreTrait;
use crate::diagnostics::shown_text;
use crate::driver::FrontendOutput;
use crate::field_names;
use crate::ir;

/// The names that the parser makes for values of its own start with this, and a number
/// follows that depends on the place.
const PARSER_NAME: &str = "_$";

/// The definitions of a program.
pub(super) struct Definitions {
    all: Vec<Definition>,
    by_key: BTreeMap<String, usize>,
    by_name: BTreeMap<String, Vec<usize>>,
    by_symbol: BTreeMap<ir::SymbolId, usize>,
}

struct Definition {
    /// The module, the trait and the type around it, and its name.
    key: String,
    name: String,
    /// `None` for a type.
    symbol: Option<ir::SymbolId>,
    text: String,
    names: BTreeSet<Reference>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Reference {
    Symbol(ir::SymbolId),
    Name(String),
}

/// Why a function can do something else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Change {
    /// Its own code is different.
    Own,
    /// It uses the definition with this name, whose code is different.
    Uses(String),
}

impl Definitions {
    pub(super) fn of_program(front: &FrontendOutput) -> Self {
        let mut found = Self {
            all: Vec::new(),
            by_key: BTreeMap::new(),
            by_name: BTreeMap::new(),
            by_symbol: BTreeMap::new(),
        };
        let program = &front.ir;
        let types = program.types.iter().map(|def| (def.id, def.repr.as_str()));
        let types = types.collect::<BTreeMap<_, _>>();
        let symbols = program.items.iter().flat_map(ir::Item::functions);
        let symbols = symbols.map(|func| (func.symbol, func.name.as_str()));
        let context = Context {
            types,
            functions: symbols.collect(),
        };
        for (index, item) in program.items.iter().enumerate() {
            found.item(front, index, item, &context);
        }
        for (name, (params, target)) in &front.typecheck.type_aliases {
            let mut text = Text::new(&context);
            let _ = write!(text.out, "alias {params:?} ");
            text.type_name(target);
            found.add(format!("alias {name}"), name, None, text);
        }
        found
    }

    fn item(&mut self, front: &FrontendOutput, index: usize, item: &ir::Item, context: &Context) {
        let module = front.item_modules.get(index).and_then(Option::as_ref);
        // The entry file can have another module name in each version.
        let module = module.filter(|module| front.ir.module.as_ref() != Some(module));
        let module = module.map_or(String::new(), |module| module.join("."));
        let mut functions = |container: String, functions: &[ir::Function]| {
            let is_trait = matches!(item, ir::Item::Trait(_));
            for func in functions {
                let mut text = Text::new(context);
                text.function(func);
                if is_trait {
                    // A call of the method runs that of an `impl`.
                    text.refer(last_part(&func.name));
                }
                let key = format!("fn {module} {container} {}", func.name);
                self.add(key, &func.name, Some(func.symbol), text);
            }
        };
        match item {
            ir::Item::Function(func) => functions(String::new(), std::slice::from_ref(func)),
            ir::Item::Trait(def) => functions(format!("trait {}", def.name), &def.methods),
            ir::Item::Impl(def) => {
                let args = def.target.iter().chain(&def.trait_args);
                let args = args.map(|ty| context.type_text(*ty));
                let args = args.collect::<Vec<_>>().join(", ");
                functions(format!("impl {} {args}", def.trait_name), &def.methods);
            }
            ir::Item::Struct(def) => {
                let mut text = Text::new(context);
                text.structure(def);
                self.add(format!("type {module} {}", def.name), &def.name, None, text);
            }
            ir::Item::Enum(def) => {
                let mut text = Text::new(context);
                text.enumeration(def);
                let variants = def.variants.iter().map(|variant| variant.name.clone());
                let at = self.all.len();
                self.add(format!("type {module} {}", def.name), &def.name, None, text);
                for variant in variants {
                    self.by_name.entry(variant).or_default().push(at);
                }
            }
            ir::Item::Effect(_) => {}
        }
    }

    fn add(&mut self, key: String, name: &str, symbol: Option<ir::SymbolId>, text: Text) {
        let at = self.all.len();
        let mut key = key;
        while self.by_key.contains_key(&key) {
            key.push('\'');
        }
        let name = decode_internal_const(name).unwrap_or(name);
        let names = BTreeSet::from([name, last_part(name)]);
        for name in names {
            self.by_name.entry(name.to_string()).or_default().push(at);
        }
        self.by_symbol.extend(symbol.map(|symbol| (symbol, at)));
        self.by_key.insert(key.clone(), at);
        self.all.push(Definition {
            key,
            name: name.to_string(),
            symbol,
            text: text.out,
            names: text.names,
        });
    }

    /// The symbol of the function here that `symbol` is in the program of `other`.
    pub(super) fn same_function(
        &self,
        other: &Definitions,
        symbol: ir::SymbolId,
    ) -> Option<ir::SymbolId> {
        let key = &other.all[*other.by_symbol.get(&symbol)?].key;
        self.all[*self.by_key.get(key)?].symbol
    }

    /// The functions here that can do something else than in `old`, or are new.
    pub(super) fn changes_since(&self, old: &Definitions) -> BTreeMap<ir::SymbolId, Change> {
        let mut names = BTreeMap::<&str, usize>::new();
        for name in self.by_name.keys() {
            names.insert(name, self.all.len() + names.len());
        }
        // The definitions, and then the names. An edge goes to what uses it.
        let mut users = vec![Vec::new(); self.all.len() + names.len()];
        for (name, place) in &names {
            for at in &self.by_name[*name] {
                users[*at].push(*place);
            }
        }
        for (at, definition) in self.all.iter().enumerate() {
            for name in &definition.names {
                let used = match name {
                    Reference::Symbol(symbol) => self.by_symbol.get(symbol),
                    Reference::Name(name) => names.get(name.as_str()),
                };
                if let Some(used) = used {
                    users[*used].push(at);
                }
            }
        }
        let mut causes = vec![None::<String>; users.len()];
        let mut open = VecDeque::new();
        for (at, definition) in self.all.iter().enumerate() {
            let before = old.by_key.get(&definition.key).map(|it| &old.all[*it].text);
            if before != Some(&definition.text) {
                causes[at] = Some(shown_text(definition.name.clone()));
                open.push_back(at);
            }
        }
        for (name, place) in &names {
            let keys = |of: &Definitions| {
                let places = of.by_name.get(*name).into_iter().flatten();
                let keys = places.map(|at| of.all[*at].key.clone());
                keys.collect::<BTreeSet<_>>()
            };
            if causes[*place].is_none() && keys(self) != keys(old) {
                causes[*place] = Some(shown_text((*name).to_string()));
                open.push_back(*place);
            }
        }
        let own = causes.iter().map(Option::is_some).collect::<Vec<_>>();
        while let Some(at) = open.pop_front() {
            for user in users[at].clone() {
                if causes[user].is_none() {
                    causes[user] = causes[at].clone();
                    open.push_back(user);
                }
            }
        }
        let changes = self.by_symbol.iter().filter_map(|(symbol, at)| {
            let cause = causes[*at].clone()?;
            let change = if own[*at] {
                Change::Own
            } else {
                Change::Uses(cause)
            };
            Some((*symbol, change))
        });
        changes.collect()
    }
}

/// `total` for `Item::total`.
fn last_part(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

struct Context<'p> {
    types: BTreeMap<ir::TypeId, &'p str>,
    functions: BTreeMap<ir::SymbolId, &'p str>,
}

impl<'p> Context<'p> {
    fn type_text(&self, id: ir::TypeId) -> &'p str {
        self.types.get(&id).copied().unwrap_or_default()
    }
}

/// Writes a definition.
struct Text<'c, 'p> {
    context: &'c Context<'p>,
    out: String,
    names: BTreeSet<Reference>,
    /// The local names at the present place.
    locals: Vec<String>,
}

impl<'c, 'p> Text<'c, 'p> {
    fn new(context: &'c Context<'p>) -> Self {
        Self {
            context,
            out: String::new(),
            names: BTreeSet::new(),
            locals: Vec::new(),
        }
    }

    fn word(&mut self, word: &str) {
        self.out.push_str(word);
        self.out.push(' ');
    }

    fn refer(&mut self, name: &str) {
        self.names.insert(Reference::Name(name.to_string()));
    }

    fn type_name(&mut self, ty: &str) {
        self.word(ty);
        for name in ty.split(|c: char| "[](), <>&:=+".contains(c)) {
            if !name.is_empty() {
                self.refer(name);
            }
        }
    }

    fn ty(&mut self, id: ir::TypeId) {
        self.type_name(self.context.type_text(id));
    }

    fn function(&mut self, func: &ir::Function) {
        let flags = [
            func.is_async,
            func.is_unsafe,
            func.is_extern,
            func.is_intrinsic,
            func.is_total,
        ];
        let effects = func.effects.iter().chain(&func.capabilities);
        let effects = effects.collect::<BTreeSet<_>>();
        let _ = write!(self.out, "fn {flags:?} {effects:?} ");
        self.generics(&func.generics);
        for param in &func.params {
            self.word(if param.mutable_receiver {
                "mut"
            } else {
                "param"
            });
            self.ty(param.ty);
            self.locals.push(param.name.clone());
        }
        self.ty(func.ret_type);
        for clause in func.requires_clauses() {
            self.word("requires");
            self.expr(clause);
        }
        let scope = self.locals.len();
        self.locals.push("result".to_string());
        for clause in func.ensures_clauses() {
            self.word("ensures");
            self.expr(clause);
        }
        self.locals.truncate(scope);
        self.block(&func.body);
    }

    fn generics(&mut self, generics: &[ir::GenericParam]) {
        for param in generics {
            self.word(&param.name);
            for bound in &param.bounds {
                self.type_name(bound);
            }
        }
    }

    fn structure(&mut self, def: &ir::StructDef) {
        let _ = write!(self.out, "struct {:?} ", def.shape);
        self.generics(&def.generics);
        for field in &def.fields {
            self.word(&field.name);
            self.word(field_names::written(&field.name, &field.attrs));
            self.ty(field.ty);
            if let Some(value) = &field.default_value {
                self.expr(value);
            }
        }
        if let Some(clause) = &def.invariant {
            self.word("invariant");
            self.locals
                .extend(def.fields.iter().map(|it| it.name.clone()));
            self.expr(clause);
        }
    }

    fn enumeration(&mut self, def: &ir::EnumDef) {
        self.word("enum");
        self.generics(&def.generics);
        for variant in &def.variants {
            self.word(&variant.name);
            if let Some(payload) = variant.payload {
                self.ty(payload);
            }
        }
    }

    /// The place of a local name, or the name of something else.
    fn name(&mut self, name: &str) {
        match self.locals.iter().rposition(|local| local == name) {
            Some(place) => {
                let _ = write!(self.out, "%{place} ");
            }
            None => {
                self.word(name);
                self.refer(name);
                self.refer(last_part(name));
                // `Item::new` depends on `Item` too.
                if let Some((ty, _)) = name.split_once("::") {
                    self.refer(ty);
                }
            }
        }
    }

    fn bind(&mut self, name: &str) {
        if name.starts_with(PARSER_NAME) {
            // It says what the value is for.
            let kind = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '_');
            self.word(kind);
        }
        self.locals.push(name.to_string());
    }

    fn block(&mut self, block: &ir::Block) {
        let scope = self.locals.len();
        self.word("{");
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
        if let Some(tail) = &block.tail {
            self.word("tail");
            self.expr(tail);
        }
        self.word("}");
        self.locals.truncate(scope);
    }

    fn stmt(&mut self, stmt: &ir::Stmt) {
        match stmt {
            ir::Stmt::Let {
                name,
                mutable,
                ty,
                pattern,
                expr,
                ..
            } => {
                self.word(if *mutable { "let mut" } else { "let" });
                if let Some(ty) = ty {
                    self.ty(*ty);
                }
                self.expr(expr);
                if let Some(pattern) = pattern {
                    self.pattern(pattern);
                }
                self.bind(name);
            }
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                ..
            } => {
                let _ = write!(self.out, "set {op:?} ");
                self.name(target);
                for step in path {
                    match step {
                        ir::PlaceProjection::Field { name, .. } => {
                            self.word(".");
                            self.word(name);
                        }
                        ir::PlaceProjection::Index { binding, .. } => {
                            self.word("[]");
                            self.name(binding);
                        }
                    }
                }
                self.expr(expr);
            }
            ir::Stmt::Expr { expr, .. } => {
                self.word("do");
                self.expr(expr);
            }
            ir::Stmt::Return { expr, .. } => {
                self.word("return");
                self.maybe(expr.as_ref());
            }
            ir::Stmt::Assert { expr, message, .. } => {
                let _ = write!(self.out, "assert {message:?} ");
                self.expr(expr);
            }
        }
    }

    fn maybe(&mut self, expr: Option<&ir::Expr>) {
        match expr {
            Some(expr) => self.expr(expr),
            None => self.word("-"),
        }
    }

    fn exprs(&mut self, exprs: &[ir::Expr]) {
        self.word("(");
        for expr in exprs {
            self.expr(expr);
        }
        self.word(")");
    }

    fn label(&mut self, label: Option<&String>) {
        if let Some(label) = label {
            self.word("'");
            self.word(label);
        }
    }

    fn expr(&mut self, expr: &ir::Expr) {
        match &expr.kind {
            ir::ExprKind::Int(value, meta) => {
                let suffix = meta.as_ref().map(|it| it.suffix_text.as_str());
                let _ = write!(self.out, "{value}{} ", suffix.unwrap_or_default());
            }
            ir::ExprKind::Float(value, meta) => {
                let suffix = meta.as_ref().map(|it| it.suffix_text.as_str());
                let _ = write!(self.out, "{value:?}{} ", suffix.unwrap_or_default());
            }
            ir::ExprKind::Bool(value) => {
                let _ = write!(self.out, "{value} ");
            }
            ir::ExprKind::Char(value) => {
                let _ = write!(self.out, "{value:?} ");
            }
            ir::ExprKind::String(value) => {
                let _ = write!(self.out, "{value:?} ");
            }
            ir::ExprKind::TemplateLiteral { template, args } => {
                let _ = write!(self.out, "template {template:?} ");
                self.refer(CoreTrait::Display.method());
                self.exprs(args);
            }
            ir::ExprKind::Unit => self.word("()"),
            ir::ExprKind::Var(name) => self.name(name),
            ir::ExprKind::Call {
                callee,
                args,
                arg_names,
                symbol,
                type_args,
                ..
            } => {
                let known = symbol.and_then(|it| Some((it, *self.context.functions.get(&it)?)));
                self.word("call");
                match (&callee.kind, known) {
                    (ir::ExprKind::Var(_), Some((_, name))) => self.word(name),
                    (ir::ExprKind::FieldAccess { base, .. }, Some((_, name))) => {
                        self.expr(base);
                        self.word(name);
                    }
                    (ir::ExprKind::FieldAccess { base, field }, None) => {
                        self.expr(base);
                        self.word(field);
                        self.refer(field);
                    }
                    _ => self.expr(callee),
                }
                if let Some((symbol, _)) = known {
                    self.names.insert(Reference::Symbol(symbol));
                }
                for name in arg_names.iter().flatten() {
                    self.word(name);
                }
                for ty in type_args {
                    self.ty(*ty);
                }
                self.exprs(args);
            }
            ir::ExprKind::Closure {
                params,
                ret_type,
                body,
            } => {
                let scope = self.locals.len();
                self.word("closure");
                self.ty(*ret_type);
                for param in params {
                    if let Some(ty) = param.ty {
                        self.ty(ty);
                    }
                    self.locals.push(param.name.clone());
                }
                self.block(body);
                self.locals.truncate(scope);
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.word("if");
                self.expr(cond);
                self.block(then_block);
                self.block(else_block);
            }
            ir::ExprKind::While { cond, body, label } => {
                self.word("while");
                self.label(label.as_ref());
                self.expr(cond);
                self.block(body);
            }
            ir::ExprKind::Loop { body, label } => {
                self.word("loop");
                self.label(label.as_ref());
                self.block(body);
            }
            ir::ExprKind::Break { expr, label } => {
                self.word("break");
                self.label(label.as_ref());
                self.maybe(expr.as_deref());
            }
            ir::ExprKind::Continue { label } => {
                self.word("continue");
                self.label(label.as_ref());
            }
            ir::ExprKind::Return { expr } => {
                self.word("return");
                self.maybe(expr.as_deref());
            }
            ir::ExprKind::Match { expr, arms } => {
                self.word("match");
                self.expr(expr);
                for arm in arms {
                    let scope = self.locals.len();
                    self.word("arm");
                    self.pattern(&arm.pattern);
                    if let Some(guard) = &arm.guard {
                        self.word("if");
                        self.expr(guard);
                    }
                    self.word("=>");
                    self.expr(&arm.body);
                    self.locals.truncate(scope);
                }
            }
            ir::ExprKind::Binary { op, lhs, rhs } => {
                match op {
                    BinOp::Eq | BinOp::Ne => self.refer(CoreTrait::Eq.method()),
                    op if op.is_comparison() => self.refer(CoreTrait::Ord.method()),
                    _ => {}
                }
                let _ = write!(self.out, "{op:?} ");
                self.expr(lhs);
                self.expr(rhs);
            }
            ir::ExprKind::Unary { op, expr } => {
                let _ = write!(self.out, "{op:?} ");
                self.expr(expr);
            }
            ir::ExprKind::Borrow { mutable, expr } => {
                self.word(if *mutable { "&mut" } else { "&" });
                self.expr(expr);
            }
            ir::ExprKind::Await { expr } => {
                self.word("await");
                self.expr(expr);
            }
            ir::ExprKind::Try { expr } => {
                self.word("?");
                self.expr(expr);
            }
            ir::ExprKind::UnsafeBlock { block } => {
                self.word("unsafe");
                self.block(block);
            }
            ir::ExprKind::Block { block } => self.block(block),
            ir::ExprKind::StructInit { name, fields } => {
                self.word("new");
                self.type_name(name);
                for (name, value, _) in fields {
                    self.word(name);
                    self.expr(value);
                }
            }
            ir::ExprKind::FieldAccess { base, field } => {
                self.word(".");
                self.word(field);
                self.expr(base);
            }
        }
    }

    fn pattern(&mut self, pattern: &ir::Pattern) {
        match &pattern.kind {
            ir::PatternKind::Wildcard => self.word("_"),
            ir::PatternKind::Var(name) if name.starts_with(char::is_uppercase) => self.name(name),
            ir::PatternKind::Var(name) => {
                self.word("bind");
                self.bind(name);
            }
            ir::PatternKind::Int(value, _) => {
                let _ = write!(self.out, "{value} ");
            }
            ir::PatternKind::Bool(value) => {
                let _ = write!(self.out, "{value} ");
            }
            ir::PatternKind::Char(value) => {
                let _ = write!(self.out, "{value:?} ");
            }
            ir::PatternKind::String(value) => {
                let _ = write!(self.out, "{value:?} ");
            }
            ir::PatternKind::Float(value) => {
                let _ = write!(self.out, "{value:?} ");
            }
            ir::PatternKind::Unit => self.word("()"),
            ir::PatternKind::Or { patterns } => {
                self.word("or");
                // Each part binds the names of the first one, but in an order of its own.
                let scope = self.locals.len();
                let mut first = None;
                for pattern in patterns {
                    self.pattern(pattern);
                    let names = self.locals.split_off(scope);
                    let first = first.get_or_insert_with(|| names.clone());
                    for name in &names {
                        let place = first.iter().position(|it| it == name);
                        let _ = write!(self.out, "{place:?} ");
                    }
                }
                self.locals.extend(first.unwrap_or_default());
                self.word("end");
            }
            ir::PatternKind::Variant { name, args } => {
                self.word("variant");
                self.name(name);
                for pattern in args {
                    self.pattern(pattern);
                }
                self.word("end");
            }
            ir::PatternKind::Struct {
                name,
                fields,
                has_rest,
            } => {
                let _ = write!(self.out, "fields {has_rest} ");
                self.name(name);
                for field in fields {
                    self.word(&field.name);
                    self.pattern(&field.pattern);
                }
                self.word("end");
            }
            ir::PatternKind::Range {
                start,
                end,
                inclusive,
            } => {
                let _ = write!(self.out, "range {inclusive} ");
                for bound in [start, end] {
                    let bound = bound.as_ref().map(ast::RangeBound::render);
                    self.word(&bound.unwrap_or_default());
                }
            }
            ir::PatternKind::Binding { name, pattern } => {
                self.word("whole");
                self.bind(name);
                self.pattern(pattern);
            }
        }
    }
}
