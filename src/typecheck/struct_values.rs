//! Tuple structs, newtypes, tuples and lists in compile-time expressions.
//!
//! `const HTTP: Port = Port(80);` and `port: Port = Port(80)` in a struct have a value
//! that the check computes, with the invariant of the struct. A constant whose value
//! breaks the invariant is an error of the check (`E1317`), and a program with one that
//! holds does not check it again.
//!
//! The value of `const PRIMES: Vec[Int] = [2, 3, 5];` is a list that the compiler writes into the
//! program. A list can have many thousands of elements, so it is not checked as the nested calls
//! of `vec.push` that a list in a function is.

use super::*;
use crate::const_eval::{self, ConstEvalError, ConstEvalErrorKind};
use crate::const_eval::{ConstLookup, ConstValue, NumKind};
use crate::ownership::visit_expr;

/// How deep invariants can build values that have invariants again.
const MAX_DEPTH: usize = 16;

/// How many invariants one value can need, each for other types.
const MAX_INVARIANTS: usize = 64;

/// The call of the constructor of a tuple struct or a newtype.
#[derive(Debug, Clone)]
struct Constructor {
    /// The name of the struct.
    name: String,
    /// The type of each field, with the type arguments.
    fields: Vec<String>,
    /// The type arguments of the struct by the names of its type parameters.
    types: BTreeMap<String, String>,
    /// The key of the invariant, see [`Checker::invariant_key`].
    invariant: String,
}

/// The constructors in compile-time expressions, and the invariants of all structs.
#[derive(Debug, Default)]
pub(super) struct StructValues {
    constructors: BTreeMap<ir::NodeId, Constructor>,
    /// The type of each tuple and list in a compile-time expression.
    containers: BTreeMap<ir::NodeId, String>,
    invariants: BTreeMap<String, ir::Expr>,
    /// The fields of the values whose invariants are computed now, each for a value in
    /// the invariant before.
    open: Vec<Vec<ConstValue>>,
}

impl Checker<'_> {
    /// Whether `callee` in a compile-time expression names a tuple struct or a newtype.
    pub(super) fn names_tuple_struct(&self, callee: &ir::Expr) -> bool {
        let ir::ExprKind::Var(name) = &callee.kind else {
            return false;
        };
        let mut found = self.struct_candidates(name);
        found.extend((self.constructor_of_alias(name)).map(|it| it.base().to_string()));
        let mut found = found.iter().filter_map(|it| self.visible_struct_info(it));
        found.any(|info| info.shape.has_constructor())
    }

    /// Notes the constructor call `node` of a value of the type `ty`, when its value can
    /// be needed at compile time.
    pub(super) fn record_constructor(&mut self, node: ir::NodeId, ty: &str) {
        if !self.in_compile_time_expr && self.current_invariant.is_none() {
            return;
        }
        let ty = self.normalize_type(ty);
        let Some(info) = self.find_struct(&ty) else {
            return;
        };
        let Some(types) = bindings_from_applied_type(&ty, &info.generics) else {
            return;
        };
        let params = info.generics.iter().cloned().collect();
        let field = |index: usize| {
            let raw = self.types.get(info.fields.get(&index.to_string())?)?;
            Some(self.normalize_type(&substitute_type_vars(raw, &types, &params)))
        };
        let fields = (0..info.fields.len()).map_while(field).collect();
        let name = base_type_name(&ty).to_string();
        let base = Self::unqualified_name(&name);
        let constructor = Constructor {
            invariant: self.invariant_key(Some(&info.module), base),
            fields,
            types,
            name,
        };
        self.struct_values.constructors.insert(node, constructor);
    }

    /// Notes the `invariant` of the struct `name` in the current module. Its fields are
    /// names there.
    pub(super) fn record_invariant(&mut self, name: &str, invariant: &ir::Expr) {
        let key = self.invariant_key(None, name);
        let invariants = &mut self.struct_values.invariants;
        invariants.insert(key, invariant.clone());
    }

    /// The invariant of the struct `name` of this module, with names in place of `self`.
    pub(super) fn recorded_invariant(&self, name: &str) -> Option<ir::Expr> {
        let key = self.invariant_key(None, name);
        self.struct_values.invariants.get(&key).cloned()
    }

    /// Notes the type of the tuple or list `node` in a compile-time expression.
    pub(super) fn record_container(&mut self, node: ir::NodeId, ty: &str) {
        if self.in_compile_time_expr {
            self.struct_values.containers.insert(node, ty.to_string());
        }
    }

    /// The type of the list `[args]` in a compile-time expression.
    pub(super) fn check_constant_list(
        &mut self,
        expr: &ir::Expr,
        args: &[ir::Expr],
        list_ty: Option<&str>,
    ) -> String {
        let element = list_ty.and_then(|ty| {
            let ty = self.normalize_type(ty);
            let is_list = base_type_name(&ty) == "Vec";
            let args = extract_generic_args(&ty).filter(|_| is_list);
            args.and_then(|args| args.into_iter().next())
        });
        let mut element = element.filter(|ty| !contains_unresolved_type(ty));
        for (index, arg) in args.iter().enumerate() {
            let ty = self.check_expr_with_expected(
                arg,
                &mut BTreeMap::new(),
                &BTreeSet::new(),
                &mut ExprContext::default(),
                true,
                element.as_deref(),
            );
            let wanted = element.get_or_insert_with(|| ty.clone()).clone();
            if !self.types_compatible(&wanted, &ty) {
                let error = Diagnostic::error(
                    "E1288",
                    format!("element {index} of the list has type '{ty}', and the list has elements of type '{wanted}'"),
                    self.file,
                    arg.span,
                );
                let error = error.with_help("give all elements of a list the same type");
                self.push_type_mismatch(&wanted, &ty, error);
            }
        }
        let element = element.unwrap_or_else(|| "<?>".to_string());
        if self.has_one_owner(&element) {
            let message = format!(
                "a constant cannot be a list of '{element}': such a value has one owner, and each use of the constant would need its own"
            );
            let help = "make the list in a function";
            self.diagnostics
                .push(Diagnostic::error("E1287", message, self.file, expr.span).with_help(help));
        }
        let ty = format!("Vec[{element}]");
        self.record_container(expr.node, &ty);
        if !contains_unresolved_type(&ty) {
            self.expr_type_hints.insert(expr.node, ty.clone());
        }
        ty
    }

    /// The value of the tuple or list `expr`, where `types` has the type parameters of the code
    /// around it.
    pub(super) fn evaluate_container(
        &mut self,
        expr: &ir::Expr,
        types: &BTreeMap<String, String>,
        stack: &mut Vec<String>,
    ) -> ConstLookup {
        let Some(ty) = self.struct_values.containers.get(&expr.node) else {
            return ConstLookup::Unknown;
        };
        let params = types.keys().cloned().collect();
        let ty = self.normalize_type(&substitute_type_vars(ty, types, &params));
        let kinds = extract_generic_args(&ty).unwrap_or_default();
        let kinds: Vec<_> = (kinds.iter())
            .map(|ty| NumKind::from_type_name(ty))
            .collect();
        let value = match &expr.kind {
            ir::ExprKind::Call { args, .. } => {
                let kind = kinds.first().copied().flatten();
                let parts = args.iter().map(|arg| (arg, kind));
                let items = self.evaluate_parts(parts, types, stack);
                items.map(|items| ConstValue::List(items.into()))
            }
            ir::ExprKind::StructInit { fields, .. } => {
                let mut fields: Vec<_> = (fields.iter())
                    .map(|(name, value, _)| (name.parse::<usize>().unwrap_or_default(), value))
                    .collect();
                fields.sort_by_key(|(index, _)| *index);
                let parts = fields.iter().map(|(_, value)| *value).zip(kinds);
                self.evaluate_parts(parts, types, stack)
                    .map(ConstValue::Struct)
            }
            _ => return ConstLookup::Unknown,
        };
        value.map_or_else(
            |failed| failed,
            |value| {
                self.keep_value(expr.node, &value, types);
                ConstLookup::Value(value)
            },
        )
    }

    /// The value of each part, which has the number kind next to it. The error is the result of
    /// the look-up of the whole value.
    fn evaluate_parts<'e>(
        &mut self,
        parts: impl Iterator<Item = (&'e ir::Expr, Option<NumKind>)>,
        types: &BTreeMap<String, String>,
        stack: &mut Vec<String>,
    ) -> Result<Vec<ConstValue>, ConstLookup> {
        let mut values = Vec::with_capacity(parts.size_hint().0);
        for (part, kind) in parts {
            let value = const_eval::eval_expr(part, kind, &mut |expr| {
                self.look_up_constant(expr, types, stack)
            });
            let value = value.map_err(ConstLookup::Error)?;
            let value = value.ok_or(ConstLookup::Failed)?;
            let value = const_eval::fit_to_slot(value, kind, part.span);
            values.push(value.map_err(ConstLookup::Error)?);
        }
        Ok(values)
    }

    /// The generated code takes the `value` of `node`. An invariant and an `impl` with type
    /// parameters have another one each time.
    fn keep_value(
        &mut self,
        node: ir::NodeId,
        value: &ConstValue,
        types: &BTreeMap<String, String>,
    ) {
        if self.struct_values.open.is_empty() && types.is_empty() {
            self.constant_values.insert(node, value.clone());
        }
    }

    /// The value that the constructor call `expr` makes, where `types` has the type
    /// parameters of the code around it.
    pub(super) fn evaluate_constructor(
        &mut self,
        expr: &ir::Expr,
        types: &BTreeMap<String, String>,
        stack: &mut Vec<String>,
    ) -> ConstLookup {
        let constructor = self.struct_values.constructors.get(&expr.node).cloned();
        let (Some(constructor), ir::ExprKind::Call { args, .. }) = (constructor, &expr.kind) else {
            return ConstLookup::Unknown;
        };
        let params: BTreeSet<_> = types.keys().cloned().collect();
        let kinds: Vec<_> = (constructor.fields.iter())
            .map(|ty| self.normalize_type(&substitute_type_vars(ty, types, &params)))
            .map(|ty| NumKind::from_type_name(&ty))
            .collect();
        let fields = match self.evaluate_parts(args.iter().zip(kinds), types, stack) {
            Ok(fields) => fields,
            Err(failed) => return failed,
        };
        let of_struct = constructor.types.iter().map(|(name, ty)| {
            let ty = substitute_type_vars(ty, types, &params);
            (name.clone(), self.normalize_type(&ty))
        });
        let of_struct = of_struct.collect();
        let value = ConstValue::Struct(fields.clone());
        match self.holds_invariant(&constructor, fields, &of_struct, stack) {
            Ok(Some(true)) => {}
            Ok(None) => return ConstLookup::Failed,
            // The error names the innermost struct once and not each one on the way.
            Err(kind @ ConstEvalErrorKind::EndlessInvariant(_)) => {
                return ConstLookup::Error(ConstEvalError {
                    kind,
                    span: expr.span,
                })
            }
            result => {
                let error = result.err().map(Box::new);
                let strukt = constructor.name;
                let info = self.core_struct(&strukt);
                let clause = match info.is_some_and(|it| it.shape.is_one_value()) {
                    true => "condition",
                    false => "invariant",
                };
                return ConstLookup::Error(ConstEvalError {
                    kind: ConstEvalErrorKind::Invariant {
                        strukt,
                        clause,
                        error,
                    },
                    span: expr.span,
                });
            }
        }
        self.keep_value(expr.node, &value, types);
        ConstLookup::Value(value)
    }

    /// Whether the invariant of the struct holds for `fields`. `None` when a constant in
    /// it failed or depends on a type parameter.
    fn holds_invariant(
        &mut self,
        constructor: &Constructor,
        fields: Vec<ConstValue>,
        types: &BTreeMap<String, String>,
        stack: &mut Vec<String>,
    ) -> Result<Option<bool>, ConstEvalErrorKind> {
        let invariant = self.struct_values.invariants.get(&constructor.invariant);
        let Some(invariant) = invariant.cloned() else {
            return Ok(Some(true));
        };
        if self.struct_values.open.len() == MAX_DEPTH {
            return Err(ConstEvalErrorKind::EndlessInvariant(
                constructor.name.clone(),
            ));
        }
        self.struct_values.open.push(fields);
        let value = const_eval::eval_expr(&invariant, None, &mut |expr| {
            self.look_up_constant(expr, types, stack)
        });
        self.struct_values.open.pop();
        let value = value.map_err(|error| error.kind)?;
        Ok(value.map(|value| value == ConstValue::Bool(true)))
    }

    /// The type of the value in a newtype or in a tuple struct with one field, when the
    /// code that is checked now can read it.
    fn value_type_in(&self, ty: &str) -> Option<String> {
        let ty = self.normalize_type(ty);
        let info = self.find_struct(&ty)?;
        if !info.shape.has_constructor() || info.fields.len() != 1 {
            return None;
        }
        let visibility = info.field_visibility.get("0").copied();
        let visibility = visibility.unwrap_or(Visibility::Public);
        if !self.field_is_accessible_from_current(&info.module, visibility) {
            return None;
        }
        let types = bindings_from_applied_type(&ty, &info.generics)?;
        let params = info.generics.iter().cloned().collect();
        let raw = self.types.get(info.fields.get("0")?)?;
        let value = self.normalize_type(&substitute_type_vars(raw, &types, &params));
        (!contains_unresolved_type(&value)).then_some(value)
    }

    /// How to get from a value of the type `found` to one of the type `expected`, when
    /// one of them is a newtype around the other.
    pub(super) fn newtype_help(&self, expected: &str, found: &str) -> Option<String> {
        if contains_unresolved_type(expected) || contains_unresolved_type(found) {
            return None;
        }
        let in_expected = self.value_type_in(expected);
        if in_expected.is_some_and(|value| self.types_compatible(&value, found)) {
            let name = Self::unqualified_name(base_type_name(expected)).to_string();
            return Some(format!(
                "`{name}(value)` makes a '{expected}' from the value"
            ));
        }
        let value = self.value_type_in(found)?;
        self.types_compatible(expected, &value)
            .then(|| format!("`.0` is the '{value}' in a '{found}'"))
    }

    /// Adds to `diagnostic` where the numbers in the operands `lhs` and `rhs` are. A
    /// newtype has no operators for numbers of its own.
    pub(super) fn with_numbers_in(
        &self,
        lhs: &str,
        rhs: &str,
        mut diagnostic: Diagnostic,
    ) -> Diagnostic {
        let operands: BTreeSet<&str> = [lhs, rhs].into();
        for operand in operands {
            let value = self.value_type_in(operand);
            if let Some(value) = value.filter(|it| self.is_number(it)) {
                diagnostic =
                    diagnostic.with_help(format!("`.0` is the '{value}' in a '{operand}'"));
            }
        }
        diagnostic
    }

    fn is_number(&self, ty: &str) -> bool {
        parse_integer_kind(ty).is_some() || parse_float_kind(ty).is_some()
    }

    /// The field that `name` stands for in the invariant that is computed now.
    pub(super) fn field_in_invariant(&self, name: &str) -> Option<&ConstValue> {
        let fields = self.struct_values.open.last()?;
        fields.get(name.parse::<usize>().ok()?)
    }

    /// Calls `evaluate` for the value of a constant. An invariant that needs it has
    /// fields of its own.
    pub(super) fn outside_invariants<R>(&mut self, evaluate: impl FnOnce(&mut Self) -> R) -> R {
        let open = std::mem::take(&mut self.struct_values.open);
        let result = evaluate(self);
        self.struct_values.open = open;
        result
    }

    /// Calls `f` for each expression that the compile-time expression `value` needs,
    /// also in the invariants of the structs that it builds, with the type parameters
    /// that count there.
    pub(super) fn visit_compile_time_expr(
        &self,
        value: &ir::Expr,
        types: &BTreeMap<String, String>,
        f: &mut dyn FnMut(&ir::Expr, &BTreeMap<String, String>),
    ) {
        let mut seen = BTreeSet::new();
        let mut pending = vec![(value, types.clone())];
        while let Some((value, types)) = pending.pop() {
            let params: BTreeSet<_> = types.keys().cloned().collect();
            visit_expr(value, &mut |expr| {
                f(expr, &types);
                let Some(constructor) = self.struct_values.constructors.get(&expr.node) else {
                    return;
                };
                let of_struct = constructor.types.iter().map(|(name, ty)| {
                    let ty = substitute_type_vars(ty, &types, &params);
                    (name.clone(), self.normalize_type(&ty))
                });
                let of_struct: BTreeMap<_, _> = of_struct.collect();
                let key = &constructor.invariant;
                if let Some(invariant) = self.struct_values.invariants.get(key) {
                    if seen.insert((key, of_struct.clone())) && seen.len() < MAX_INVARIANTS {
                        pending.push((invariant, of_struct));
                    }
                }
            });
        }
    }

    /// Whether the program can check an invariant when it computes `value`.
    pub(super) fn builds_with_invariant(&self, value: &ir::Expr) -> bool {
        let mut found = false;
        visit_expr(value, &mut |expr| {
            let constructor = self.struct_values.constructors.get(&expr.node);
            found |= constructor
                .is_some_and(|it| self.struct_values.invariants.contains_key(&it.invariant));
        });
        found
    }
}
