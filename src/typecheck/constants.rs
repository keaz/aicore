//! The values of associated constants.
//!
//! `const SIZE: Int = 12;` in an `impl` is a function without parameters. Its value
//! follows the rules of a module constant, and may also use other associated
//! constants: `Self::SIZE`, `T::SIZE`, `Header::SIZE`. Each value that does not depend
//! on a type parameter is computed here, so an overflow is an error of the check. In
//! an `impl` with type parameters the value can depend on them. The program computes
//! it then, with the checks of all arithmetic, and each use of it for one type that
//! the program writes is computed here too.

use super::*;
use crate::const_eval::{self, ConstLookup, ConstValue, NumKind};
use crate::ownership::visit_expr;
use crate::type_names::written;

/// How many times a constant can need itself for larger and larger types.
const MAX_GROWTH: usize = 16;

/// An associated constant with a value, or the default value of one.
#[derive(Debug, Clone)]
pub(super) struct ConstantItem {
    name: String,
    value: PendingCompileTimeValue,
    generics: Vec<String>,
    /// The function that has a default value. An `impl` that inherits the value has a
    /// constant of its own, which is the one that messages name.
    is_default_body: bool,
}

/// A constant, with a type for each type parameter of an associated one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ConstRef {
    Module(String),
    Item(ir::SymbolId, Vec<String>),
}

impl ConstRef {
    /// The length of the types, to see that they grow.
    fn size(&self) -> usize {
        match self {
            ConstRef::Module(_) => 0,
            ConstRef::Item(_, types) => types.iter().map(String::len).sum(),
        }
    }

    fn is_same_constant(&self, other: &ConstRef) -> bool {
        match (self, other) {
            (ConstRef::Item(this, _), ConstRef::Item(other, _)) => this == other,
            _ => self == other,
        }
    }
}

/// `LIST[9]`, where the list and the index can be constants.
#[derive(Debug, Clone)]
struct ConstantIndex {
    module: Option<String>,
    base: ir::Expr,
    index: ir::Expr,
}

/// Whether `callee` is the builtin that the parser writes for `[a, b]`.
pub(super) fn is_list_literal(callee: &ir::Expr) -> bool {
    matches!(&callee.kind, ir::ExprKind::Var(name) if name == crate::ast::VEC_LITERAL_BUILTIN)
}

/// The use of an associated constant in a total function.
#[derive(Debug, Clone)]
struct TotalUse {
    function: String,
    symbol: ir::SymbolId,
    path: String,
    item_index: usize,
    span: crate::span::Span,
}

/// The associated constants of a program, with what is known about their values.
#[derive(Debug, Default)]
pub(super) struct Constants {
    items: BTreeMap<ir::SymbolId, ConstantItem>,
    /// The expressions that name an associated constant, with their item in the program.
    uses: BTreeMap<ir::NodeId, usize>,
    impls: ir::TraitMethodImpls,
    values: BTreeMap<ConstRef, Option<ConstValue>>,
    /// The constants that total functions use.
    in_total: Vec<TotalUse>,
    indexes: BTreeMap<ir::NodeId, ConstantIndex>,
    /// The errors that are reported, by the item and the place in it.
    reported: BTreeSet<(usize, usize, usize)>,
}

impl Constants {
    /// The known values of the constants without type parameters.
    pub(super) fn of_items(&self) -> BTreeMap<ir::SymbolId, ConstValue> {
        let values = self.values.iter().filter_map(|(constant, value)| {
            let ConstRef::Item(symbol, types) = constant else {
                return None;
            };
            types.is_empty().then_some((*symbol, value.clone()?))
        });
        values.collect()
    }
}

impl Checker<'_> {
    /// Notes that the call `node` names an associated constant.
    pub(super) fn record_constant_use(&mut self, node: ir::NodeId) {
        self.constants.uses.insert(node, self.current_item_index);
    }

    /// Checks the value of the associated constant `func`, whose type is `declared`.
    pub(super) fn check_constant_value(&mut self, func: &ir::Function, declared: &str) {
        let name = written(&func.name).into_owned();
        let errors = self.error_count();
        let Some(value) = &func.body.tail else {
            return;
        };
        let context = format!("const '{name}'");
        self.validate_const_initializer(&name, value);
        let ty = self.check_compile_time_expr(value, declared);
        self.refuse_function_paths(&format!("{context} initializer"), value, errors);
        if !self.types_compatible(declared, &ty) {
            let message = format!("{context} expects type '{declared}', found '{ty}'");
            let error = Diagnostic::error("E1288", message, self.file, value.span);
            let error = error.with_help("make the const initializer type match its annotation");
            self.push_type_mismatch(declared, &ty, error);
        }
        if self.error_count() == errors {
            let item = ConstantItem {
                name,
                value: PendingCompileTimeValue {
                    item_index: self.current_item_index,
                    context,
                    expr: (**value).clone(),
                    slot_ty: declared.to_string(),
                },
                generics: func.generics.iter().map(|it| it.name.clone()).collect(),
                is_default_body: func.default_method == ir::DefaultMethod::Body,
            };
            self.constants.items.insert(func.symbol, item);
        }
    }

    /// `E1370`: the constant `name` (`Packet.SIZE`) belongs to a type, and a `dyn`
    /// value does not say its type.
    pub(super) fn report_constant_in_dyn(&mut self, name: &str, span: crate::span::Span) {
        let message = format!(
            "trait '{name}' is not object-safe: a trait with an associated constant cannot be `dyn`"
        );
        let help = "use a type parameter with the trait as its bound, or make the constant a method with `self`";
        self.diagnostics
            .push(Diagnostic::error("E1370", message, self.file, span).with_help(help));
    }

    /// The type of `value`, which has to be known at compile time.
    pub(super) fn check_compile_time_expr(&mut self, value: &ir::Expr, expected: &str) -> String {
        self.in_compile_time_expr = true;
        let ty = self.check_expr_with_expected(
            value,
            &mut BTreeMap::new(),
            &BTreeSet::new(),
            &mut ExprContext::default(),
            true,
            Some(expected),
        );
        self.in_compile_time_expr = false;
        ty
    }

    /// `E1287` for each path in the checked value `value` that is no constant, such as
    /// `Color::Red`. `errors` is the number of errors before the value.
    pub(super) fn refuse_function_paths(&mut self, context: &str, value: &ir::Expr, errors: usize) {
        if self.error_count() > errors {
            return;
        }
        let mut others = Vec::new();
        let mut callees = BTreeSet::new();
        visit_expr(value, &mut |expr| {
            if let ir::ExprKind::Call { callee, .. } = &expr.kind {
                callees.insert(callee.node);
            }
            if let Some(path) = associated::path_of_type(expr) {
                if !self.constants.uses.contains_key(&expr.node) {
                    others.push((expr.node, associated::without_type_args(path), expr.span));
                }
            }
        });
        others.retain(|(node, ..)| !callees.contains(node));
        for (_, path, span) in others {
            let message = format!("{context} can only reference other constants, found '{path}'");
            let error = Diagnostic::error("E1287", message, self.file, span);
            self.diagnostics
                .push(error.with_help("reference a previously declared const symbol"));
        }
    }

    /// Evaluates every associated constant that the check accepted.
    pub(super) fn evaluate_constants(&mut self) {
        if self.constants.uses.is_empty() && self.constants.items.is_empty() {
            return;
        }
        self.constants.impls = self.collect_trait_method_impls();
        for total_use in std::mem::take(&mut self.constants.in_total) {
            if self.may_panic(total_use.symbol, &mut BTreeSet::new()) {
                self.report_total_constant(&total_use);
            }
        }
        let items = self.constants.items.iter();
        let own_types = items.map(|(symbol, item)| (*symbol, item.generics.clone()));
        let own_types: Vec<_> = own_types.collect();
        let uses: Vec<_> = self.constants.uses.keys().copied().collect();
        let uses = uses.into_iter();
        let uses: Vec<_> = uses
            .filter_map(|node| self.constant_of(node, &BTreeMap::new()))
            .collect();

        let mut done = BTreeSet::new();
        let items = own_types
            .into_iter()
            .map(|(symbol, types)| ConstRef::Item(symbol, types));
        for constant in items.chain(uses) {
            if self.find_constant_cycle(&constant, &mut Vec::new(), &mut done) {
                self.evaluate_constant(&constant);
            }
        }
    }

    /// Notes that the total function `function` uses the associated constant `symbol`.
    pub(super) fn record_total_constant(
        &mut self,
        function: &str,
        symbol: ir::SymbolId,
        path: &str,
        span: crate::span::Span,
    ) {
        self.constants.in_total.push(TotalUse {
            function: function.to_string(),
            symbol,
            path: path.to_string(),
            item_index: self.current_item_index,
            span,
        });
    }

    /// Whether the program can compute a value for the constant `symbol` that does not
    /// fit or that breaks an invariant. The check computes the value of a constant without
    /// type parameters.
    fn may_panic(&self, symbol: ir::SymbolId, seen: &mut BTreeSet<ir::SymbolId>) -> bool {
        if !seen.insert(symbol) {
            return false;
        }
        if let Some(impls) = self.constants.impls.get(&symbol) {
            return impls.symbols().any(|it| self.may_panic(it, seen));
        }
        let item = self.constants.items.get(&symbol);
        let Some(item) = item.filter(|it| !it.generics.is_empty()) else {
            return false;
        };
        let mut has_arithmetic = false;
        let mut needed = Vec::new();
        visit_expr(&item.value.expr, &mut |expr| match &expr.kind {
            ir::ExprKind::Binary { op, .. } => {
                has_arithmetic |= !op.is_comparison() && !matches!(op, BinOp::And | BinOp::Or);
            }
            ir::ExprKind::Unary { op, expr } => {
                let is_literal = matches!(expr.kind, ir::ExprKind::Int(..));
                has_arithmetic |= *op == crate::ast::UnaryOp::Neg && !is_literal;
            }
            _ => needed.extend(self.call_symbols.get(&expr.node)),
        });
        has_arithmetic
            || self.builds_with_invariant(&item.value.expr)
            || needed.into_iter().any(|it| self.may_panic(it, seen))
    }

    fn report_total_constant(&mut self, total_use: &TotalUse) {
        let TotalUse { function, path, .. } = total_use;
        let message = format!(
            "total function '{function}' may panic: an `impl` with type parameters computes the constant '{path}', and that can overflow or break an invariant"
        );
        let help =
            "remove `total`, or give the constant a value without arithmetic and invariants there";
        self.activate_item_file(total_use.item_index);
        self.diagnostics
            .push(Diagnostic::error("E2015", message, self.file, total_use.span).with_help(help));
    }

    /// Records the value of each use of an associated constant whose type is known.
    pub(super) fn record_constant_values(&mut self) {
        let uses: Vec<_> = self.constants.uses.keys().copied().collect();
        for node in uses {
            let constant = self.constant_of(node, &BTreeMap::new());
            if let Some(value) = constant.and_then(|it| self.evaluate_constant(&it)) {
                self.constant_values.insert(node, value);
            }
        }
    }

    /// The constant that the expression `node` names, where `types` has the type
    /// parameters of the code around it. `None` when only the program knows the type.
    fn constant_of(&self, node: ir::NodeId, types: &BTreeMap<String, String>) -> Option<ConstRef> {
        let symbol = *self.call_symbols.get(&node)?;
        let Some(args) = self.call_type_args.get(&node) else {
            return Some(ConstRef::Item(symbol, Vec::new()));
        };
        let params = types.keys().cloned().collect();
        let concrete = |ty: &String| self.normalize_type(&substitute_type_vars(ty, types, &params));
        let Some(own) = &args.own else {
            let args = args.types.iter().map(concrete).collect();
            return Some(ConstRef::Item(symbol, args));
        };
        let args = std::iter::once(own).chain(&args.types);
        let args: Vec<_> = args.map(|ty| impl_type_key(&concrete(ty))).collect();
        let impls = self.constants.impls.get(&symbol)?;
        let (symbol, types) = impls.find_with_types(&args)?;
        Some(ConstRef::Item(symbol, types))
    }

    fn constant_item(
        &self,
        constant: &ConstRef,
    ) -> Option<(ConstantItem, BTreeMap<String, String>)> {
        let ConstRef::Item(symbol, types) = constant else {
            return None;
        };
        let item = self.constants.items.get(symbol)?.clone();
        let types = item.generics.iter().cloned().zip(types.iter().cloned());
        let types = types.collect();
        Some((item, types))
    }

    /// The constants that the value of `constant` names.
    fn constants_in(&self, constant: &ConstRef) -> Vec<ConstRef> {
        let (value, types) = match constant {
            ConstRef::Module(name) => {
                let value = self.compile_time_evals.consts.get(name);
                (value.cloned(), BTreeMap::new())
            }
            ConstRef::Item(..) => {
                let item = self.constant_item(constant);
                item.map_or((None, BTreeMap::new()), |(item, types)| {
                    (Some(item.value), types)
                })
            }
        };
        let mut found = Vec::new();
        if let Some(value) = value {
            self.visit_compile_time_expr(&value.expr, &types, &mut |expr, types| {
                if self.constants.uses.contains_key(&expr.node) {
                    found.extend(self.constant_of(expr.node, types));
                } else if let ir::ExprKind::Var(name) = &expr.kind {
                    if self.compile_time_evals.consts.contains_key(name) {
                        found.push(ConstRef::Module(name.clone()));
                    }
                }
            });
        }
        found
    }

    /// Reports `E1347` when the value of `constant` needs itself. Then no constant on
    /// the way has a value, and the result is `false`.
    fn find_constant_cycle(
        &mut self,
        constant: &ConstRef,
        stack: &mut Vec<ConstRef>,
        done: &mut BTreeSet<ConstRef>,
    ) -> bool {
        if done.contains(constant) {
            return true;
        }
        let start = stack.iter().position(|it| it == constant);
        let size = constant.size();
        let mut smaller = stack
            .iter()
            .filter(|it| it.is_same_constant(constant) && it.size() < size);
        if start.is_some() || smaller.nth(MAX_GROWTH).is_some() {
            let first = |it: &ConstRef| it.is_same_constant(constant);
            let start = start.or_else(|| stack.iter().position(first));
            let cycle = stack[start.unwrap_or(0)..].to_vec();
            // A cycle of module constants is `E1316`.
            if cycle.iter().any(|it| matches!(it, ConstRef::Item(..))) {
                self.report_constant_cycle(&cycle, size > cycle[0].size());
                for constant in stack.iter() {
                    self.constants.values.insert(constant.clone(), None);
                    if let ConstRef::Module(name) = constant {
                        self.compile_time_evals.values.insert(name.clone(), None);
                    }
                }
                return false;
            }
            return true;
        }
        stack.push(constant.clone());
        let needed = self.constants_in(constant);
        let is_fine = needed
            .iter()
            .all(|it| self.find_constant_cycle(it, stack, done));
        stack.pop();
        done.insert(constant.clone());
        is_fine
    }

    fn report_constant_cycle(&mut self, cycle: &[ConstRef], grows: bool) {
        let mut names: Vec<String> = Vec::new();
        let mut first = None;
        for constant in cycle {
            let name = match self.constant_item(constant) {
                Some((item, _)) if item.is_default_body => continue,
                Some((item, _)) => {
                    let name = item.name.clone();
                    first.get_or_insert(item);
                    name
                }
                None => match constant {
                    ConstRef::Module(name) => name.clone(),
                    ConstRef::Item(..) => continue,
                },
            };
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let Some(first) = first else {
            return;
        };
        names.push(names[0].clone());
        let message = match grows {
            true => format!(
                "the value of const '{}' needs itself for larger and larger types",
                first.name
            ),
            false => format!(
                "the value of const '{}' needs itself: {}",
                first.name,
                names.join(" -> ")
            ),
        };
        let help = "give one of these constants a value that does not use the others";
        self.report_constant_error("E1347", message, help, &first.value, first.value.expr.span);
    }

    /// The value of `constant`. `None` when it has none, which is reported, or when
    /// only the program knows it.
    fn evaluate_constant(&mut self, constant: &ConstRef) -> Option<ConstValue> {
        if let ConstRef::Module(name) = constant {
            return self.evaluate_checked_const(name, &mut Vec::new());
        }
        if let Some(value) = self.constants.values.get(constant) {
            return value.clone();
        }
        let (item, types) = self.constant_item(constant)?;
        let params = types.keys().cloned().collect();
        let ty = substitute_type_vars(&item.value.slot_ty, &types, &params);
        let kind = NumKind::from_type_name(&self.normalize_type(&ty));
        let expr = &item.value.expr;
        let result = self.outside_invariants(|checker| {
            const_eval::eval_expr(expr, kind, &mut |expr| {
                checker.look_up_constant(expr, &types, &mut Vec::new())
            })
        });
        let result = result.and_then(|value| match value {
            Some(value) => const_eval::fit_to_slot(value, kind, expr.span).map(Some),
            None => Ok(None),
        });
        let value = result.unwrap_or_else(|error| {
            let of_type = types.iter().filter(|(name, ty)| name != ty);
            let of_type: Vec<_> = of_type.map(|(name, ty)| format!("{name} = {ty}")).collect();
            let of_type = match of_type.is_empty() {
                true => String::new(),
                false => format!(" with {}", written(&of_type.join(", "))),
            };
            let message = format!(
                "{}{of_type} cannot be evaluated at compile time: it {}",
                item.value.context,
                error.message()
            );
            let help = "change the initializer so its value is defined and fits the declared type";
            self.report_constant_error("E1317", message, help, &item.value, error.span);
            None
        });
        self.constants
            .values
            .insert(constant.clone(), value.clone());
        value
    }

    /// Notes `base[index]` when both can be constants: an index that is never inside of the list
    /// is an error, see [`Self::check_constant_indexes`].
    pub(super) fn note_constant_index(
        &mut self,
        node: ir::NodeId,
        base: &ir::Expr,
        index: &ir::Expr,
        locals: &BTreeMap<String, String>,
    ) {
        let names_list = match &base.kind {
            ir::ExprKind::Var(name) => {
                !locals.contains_key(name) && self.const_types.contains_key(name)
            }
            _ => associated::path_of_type(base).is_some(),
        };
        if names_list && self.can_be_constant(index, locals) {
            let index = ConstantIndex {
                module: self.current_module.clone(),
                base: base.clone(),
                index: index.clone(),
            };
            self.constants.indexes.insert(node, index);
        }
    }

    fn can_be_constant(&self, expr: &ir::Expr, locals: &BTreeMap<String, String>) -> bool {
        match &expr.kind {
            ir::ExprKind::Int(..) => true,
            ir::ExprKind::Var(name) => {
                !locals.contains_key(name) && self.const_types.contains_key(name)
            }
            ir::ExprKind::Unary { expr, .. } => self.can_be_constant(expr, locals),
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.can_be_constant(lhs, locals) && self.can_be_constant(rhs, locals)
            }
            _ => associated::path_of_type(expr).is_some(),
        }
    }

    /// `E1320` for each `LIST[9]` of a constant list with fewer elements.
    pub(super) fn check_constant_indexes(&mut self) {
        let types = BTreeMap::new();
        for found in std::mem::take(&mut self.constants.indexes).into_values() {
            let list = self.look_up_constant(&found.base, &types, &mut Vec::new());
            let ConstLookup::Value(ConstValue::List(items)) = list else {
                continue;
            };
            let kind = Some(NumKind::Int(const_eval::IntKind::INT));
            let index = const_eval::eval_expr(&found.index, kind, &mut |expr| {
                self.look_up_constant(expr, &types, &mut Vec::new())
            });
            let Ok(Some(ConstValue::Int { value, .. })) = index else {
                continue;
            };
            if !value.is_negative() && value.magnitude() < items.len() as u128 {
                continue;
            }
            self.activate_module_file(found.module.as_deref());
            let message = format!(
                "index {value} is always out of bounds: the constant list has {} elements",
                items.len()
            );
            let help = match items.len() {
                0 => "`vec.get` returns `None` for such an index".to_string(),
                len => format!(
                    "use an index from 0 to {}, or `vec.get`, which returns `None` for the others",
                    len - 1
                ),
            };
            self.diagnostics.push(
                Diagnostic::error("E1320", message, self.file, found.index.span).with_help(help),
            );
        }
    }

    /// What the name, the path or the constructor call `expr` in a compile-time
    /// expression stands for.
    pub(super) fn look_up_constant(
        &mut self,
        expr: &ir::Expr,
        types: &BTreeMap<String, String>,
        stack: &mut Vec<String>,
    ) -> ConstLookup {
        match self.look_up_written_constant(expr, types, stack) {
            // The program reads the value inside of a refinement type here.
            ConstLookup::Value(ConstValue::Struct(mut fields))
                if self.refinements.reads.contains_key(&expr.node) =>
            {
                fields.pop().map_or(ConstLookup::Failed, ConstLookup::Value)
            }
            found => found,
        }
    }

    fn look_up_written_constant(
        &mut self,
        expr: &ir::Expr,
        types: &BTreeMap<String, String>,
        stack: &mut Vec<String>,
    ) -> ConstLookup {
        match &expr.kind {
            ir::ExprKind::Call { callee, .. } if is_list_literal(callee) => {
                return self.evaluate_container(expr, types, stack);
            }
            ir::ExprKind::Call { is_path: false, .. } => {
                return self.evaluate_constructor(expr, types, stack);
            }
            ir::ExprKind::StructInit { .. } => return self.evaluate_container(expr, types, stack),
            _ => {}
        }
        let value = if self.constants.uses.contains_key(&expr.node) {
            let constant = self.constant_of(expr.node, types);
            constant.and_then(|it| self.evaluate_constant(&it))
        } else {
            let ir::ExprKind::Var(name) = &expr.kind else {
                return ConstLookup::Unknown;
            };
            if let Some(field) = self.field_in_invariant(name) {
                return ConstLookup::Value(field.clone());
            }
            if !self.compile_time_evals.consts.contains_key(name)
                && !self.compile_time_evals.blocked_consts.contains(name)
            {
                return ConstLookup::Unknown;
            }
            self.evaluate_checked_const(name, stack)
        };
        value.map_or(ConstLookup::Failed, ConstLookup::Value)
    }

    fn report_constant_error(
        &mut self,
        code: &'static str,
        message: String,
        help: &str,
        value: &PendingCompileTimeValue,
        span: crate::span::Span,
    ) {
        let place = (value.item_index, span.start, span.end);
        if self.constants.reported.insert(place) {
            self.activate_item_file(value.item_index);
            self.diagnostics
                .push(Diagnostic::error(code, message, self.file, span).with_help(help));
        }
    }
}
