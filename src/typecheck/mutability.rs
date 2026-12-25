//! Which places a program may change: an assignment (`E1266`), a `&mut self`
//! call (`E1266`) and `&mut place` (`E1267`) need a `let mut` binding, a
//! `&mut self` receiver or a `RefMut`. An element of a `Vec` is a place as well:
//! `&mut v[i]` needs a `v` that can change. `E1268` reports a `&` of something
//! that is not a place, and `E1335` a `&mut` that would get around an invariant.
//!
//! A contract may change nothing outside of itself (`E2002`): it runs at every
//! call, unless the verifier proves it.
//!
//! Whether two borrows go together is not decided here: the ownership pass
//! follows them through the program (`ownership/loans.rs`).

use super::references::is_reference_type;
use super::unused_results::Change;
use super::*;
use crate::ast::{render_field_access, ELEMENT_STEP};
use crate::parser::{STRUCT_LET_TMP_PREFIX, TUPLE_LET_TMP_PREFIX};
use crate::totality::RANGE_CUR_PREFIX;

#[derive(Debug, Clone)]
struct Binding {
    mutable: bool,
    origin: Origin,
    ty: String,
    /// The code is in a closure, and the binding is outside of it.
    is_captured: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Origin {
    /// A `let` that could become a `let mut`.
    Let,
    /// A parameter of a function or of a closure.
    Parameter,
    /// A pattern in `match`, `if let` or `while let`, the name of a `for` loop, or
    /// a `let` that takes a value apart.
    Pattern,
    /// Declared outside of the contract that uses it.
    OutsideContract,
}

/// The names in scope.
type Bindings = BTreeMap<String, Binding>;

/// How a program makes the binding `name` one that can change.
fn make_mutable(name: &str, binding: Option<&Binding>) -> String {
    match binding {
        Some(binding) if binding.origin == Origin::Parameter && name != "self" => {
            change_parameter(name, &binding.ty)
        }
        Some(binding) if binding.origin == Origin::Pattern => change_copy(name),
        _ => format!("declare `{name}` as `let mut {name}`"),
    }
}

fn change_parameter(name: &str, ty: &str) -> String {
    format!(
        "to change the value of the caller, declare the parameter as `{name}: RefMut[{ty}]` and pass `&mut` of a place; for a change that stays in this function, start it with `let mut {name} = {name};`"
    )
}

fn change_copy(name: &str) -> String {
    format!("to change a copy, start with `let mut {name} = {name};`: the value that it comes from stays as it is")
}

/// Whether the parser wrote this `let` for a `for` loop over a range or for a
/// `let` that takes a value apart: its value is a name that no source has.
fn is_made_by_parser(value: &ir::Expr) -> bool {
    match &value.kind {
        ir::ExprKind::Var(name) => [
            RANGE_CUR_PREFIX,
            TUPLE_LET_TMP_PREFIX,
            STRUCT_LET_TMP_PREFIX,
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix)),
        ir::ExprKind::FieldAccess { base, .. } => is_made_by_parser(base),
        _ => false,
    }
}

impl Checker<'_> {
    pub(super) fn check_mutability(&mut self, func: &ir::Function) {
        let params = func.params.iter().map(|param| {
            let binding = Binding {
                // A `&mut self` receiver can be updated in place.
                mutable: param.mutable_receiver,
                origin: Origin::Parameter,
                ty: self.types.get(&param.ty).cloned().unwrap_or_default(),
                is_captured: false,
            };
            (param.name.clone(), binding)
        });
        let bindings = params.collect();
        self.check_mutability_in_block(&func.body, &bindings);
    }

    /// Reports each change that the contract `clause` makes to `names`, the
    /// parameters, fields or result that it can use, with their types. It runs
    /// after the check of the types, and says nothing when that added an error
    /// to the `errors_before`.
    pub(super) fn check_contract_changes(
        &mut self,
        clause: &ir::Expr,
        names: &BTreeMap<String, String>,
        errors_before: usize,
    ) {
        if self.error_count() > errors_before {
            return;
        }
        let bindings = names.iter().map(|(name, ty)| {
            let binding = Binding {
                mutable: false,
                origin: Origin::OutsideContract,
                ty: ty.clone(),
                is_captured: false,
            };
            (name.clone(), binding)
        });
        let bindings = bindings.collect();
        self.check_mutability_in_expr(clause, &bindings);
    }

    fn report_change_in_contract(
        &mut self,
        change: String,
        (name, binding): (&str, &Binding),
        span: crate::span::Span,
    ) {
        let (value, loan) = match self.reference_kind(binding) {
            Some(_) => (format!("*{name}"), format!("&*{name}")),
            None => (name.to_string(), format!("&{name}")),
        };
        self.diagnostics.push(
            Diagnostic::error(
                "E2002",
                format!("contracts must be pure: {change}"),
                self.file,
                span,
            )
            .with_help(format!(
                "a contract runs at each call and only reads: use the value `{value}`, or lend it with `{loan}` to a function that takes a `Ref`"
            )),
        );
    }

    /// A `RefMut` from outside of a contract is read where a value is needed. Any
    /// other use hands it on to code that can change the value.
    fn check_reference_in_contract(&mut self, name: &str, expr: &ir::Expr, bindings: &Bindings) {
        let Some(binding) = bindings.get(name) else {
            return;
        };
        if binding.origin == Origin::OutsideContract
            && self.reference_kind(binding).as_deref() == Some("RefMut")
            && !self.dereferences.contains_key(&expr.node)
        {
            let change = format!("the `RefMut` '{name}' lets other code change the value");
            self.report_change_in_contract(change, (name, binding), expr.span);
        }
    }

    fn check_mutability_in_block(&mut self, block: &ir::Block, bindings: &Bindings) {
        let mut bindings = bindings.clone();
        for stmt in &block.stmts {
            match stmt {
                ir::Stmt::Let {
                    name,
                    mutable,
                    ty,
                    expr,
                    ..
                } => {
                    self.check_mutability_in_expr(expr, &bindings);
                    if name == DISCARD_BINDING {
                        continue;
                    }
                    let declared = ty.and_then(|id| self.types.get(&id));
                    let ty = declared.or_else(|| self.expr_types.get(&expr.node));
                    let binding = Binding {
                        mutable: *mutable,
                        origin: match is_made_by_parser(expr) {
                            true => Origin::Pattern,
                            false => Origin::Let,
                        },
                        ty: ty.cloned().unwrap_or_default(),
                        is_captured: false,
                    };
                    bindings.insert(name.clone(), binding);
                }
                ir::Stmt::Assign {
                    target,
                    path,
                    expr,
                    span,
                    ..
                } => {
                    self.check_mutability_in_expr(expr, &bindings);
                    self.check_assigned_binding(target, path, *span, &bindings);
                }
                ir::Stmt::Expr { expr, .. } | ir::Stmt::Assert { expr, .. } => {
                    self.check_mutability_in_expr(expr, &bindings);
                }
                ir::Stmt::Return { expr, .. } => {
                    if let Some(expr) = expr {
                        self.check_mutability_in_expr(expr, &bindings);
                    }
                }
            }
        }
        if let Some(tail) = &block.tail {
            self.check_mutability_in_expr(tail, &bindings);
        }
    }

    fn check_mutability_in_expr(&mut self, expr: &ir::Expr, bindings: &Bindings) {
        match &expr.kind {
            ir::ExprKind::Borrow {
                mutable,
                expr: inner,
            } => match self.borrowed_path(inner) {
                Some((root, place)) => {
                    for index in ir::place_indexes(inner) {
                        self.check_mutability_in_expr(index, bindings);
                    }
                    if *mutable {
                        if self.refuse_length_borrow(inner, &place, expr.span) {
                            return;
                        }
                        self.check_mutable_borrow(root, &place, expr.span, bindings);
                        self.check_invariants_around(inner, &place, expr.span);
                    }
                }
                None => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1268",
                            "borrow target must be a local variable, a field path or an element of a Vec",
                            self.file,
                            expr.span,
                        )
                        .with_help("use `&name`, `&mut name`, `&name.field` or `&name[index]` on a local binding"),
                    );
                    self.check_mutability_in_expr(inner, bindings);
                }
            },
            ir::ExprKind::Call { callee, args, .. } => {
                self.check_mutability_in_expr(callee, bindings);
                for arg in args {
                    self.check_mutability_in_expr(arg, bindings);
                }
                self.check_mutable_receiver_call(expr, callee, args, bindings);
                if let Some(value) = self.unchanged_values.get(&expr.node) {
                    let change = self.change_of(&value.root, bindings);
                    if let Some(value) = self.unchanged_values.get_mut(&expr.node) {
                        value.change = change;
                    }
                }
            }
            ir::ExprKind::TemplateLiteral { args, .. } => {
                for arg in args {
                    self.check_mutability_in_expr(arg, bindings);
                }
            }
            ir::ExprKind::Closure { params, body, .. } => {
                // The type of the closure has the types that the checker found.
                let found = self.expr_types.get(&expr.node);
                let found = found.and_then(|ty| parse_fn_type(ty)).unwrap_or_default().0;
                let mut inner = bindings.clone();
                for binding in inner.values_mut() {
                    binding.is_captured = true;
                }
                for (index, param) in params.iter().enumerate() {
                    let declared = param.ty.and_then(|id| self.types.get(&id));
                    let binding = Binding {
                        mutable: false,
                        origin: Origin::Parameter,
                        ty: found.get(index).or(declared).cloned().unwrap_or_default(),
                        is_captured: false,
                    };
                    inner.insert(param.name.clone(), binding);
                }
                self.check_mutability_in_block(body, &inner);
            }
            ir::ExprKind::Loop { body, .. }
            | ir::ExprKind::UnsafeBlock { block: body }
            | ir::ExprKind::Block { block: body } => self.check_mutability_in_block(body, bindings),
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.check_mutability_in_expr(cond, bindings);
                self.check_mutability_in_block(then_block, bindings);
                self.check_mutability_in_block(else_block, bindings);
            }
            ir::ExprKind::While { cond, body, .. } => {
                self.check_mutability_in_expr(cond, bindings);
                self.check_mutability_in_block(body, bindings);
            }
            ir::ExprKind::Break { expr: value, .. } | ir::ExprKind::Return { expr: value } => {
                if let Some(value) = value {
                    self.check_mutability_in_expr(value, bindings);
                }
            }
            ir::ExprKind::Match {
                expr: scrutinee,
                arms,
            } => {
                self.check_mutability_in_expr(scrutinee, bindings);
                for arm in arms {
                    let mut names = BTreeSet::new();
                    collect_pattern_bindings(&arm.pattern, &mut names);
                    let mut inner = bindings.clone();
                    inner.extend(names.into_iter().map(|name| {
                        // No value that a pattern takes apart has a reference in it.
                        let binding = Binding {
                            mutable: false,
                            origin: Origin::Pattern,
                            ty: String::new(),
                            is_captured: false,
                        };
                        (name, binding)
                    }));
                    if let Some(guard) = &arm.guard {
                        self.check_mutability_in_expr(guard, &inner);
                    }
                    self.check_mutability_in_expr(&arm.body, &inner);
                }
            }
            ir::ExprKind::Binary { lhs, rhs, .. } => {
                self.check_mutability_in_expr(lhs, bindings);
                self.check_mutability_in_expr(rhs, bindings);
            }
            ir::ExprKind::Unary { expr: inner, .. }
            | ir::ExprKind::Await { expr: inner }
            | ir::ExprKind::Try { expr: inner } => {
                self.check_mutability_in_expr(inner, bindings);
            }
            // `name.field` and `*name` read the value of a reference.
            ir::ExprKind::FieldAccess { base, .. } => {
                if !matches!(base.kind, ir::ExprKind::Var(_)) {
                    self.check_mutability_in_expr(base, bindings);
                }
            }
            ir::ExprKind::Var(name) => self.check_reference_in_contract(name, expr, bindings),
            ir::ExprKind::StructInit { fields, .. } => {
                for (_, value, _) in fields {
                    self.check_mutability_in_expr(value, bindings);
                }
            }
            ir::ExprKind::Int(..)
            | ir::ExprKind::Float(..)
            | ir::ExprKind::Bool(_)
            | ir::ExprKind::Char(_)
            | ir::ExprKind::String(_)
            | ir::ExprKind::Unit
            | ir::ExprKind::Continue { .. } => {}
        }
    }

    /// How the program can change the value of the variable `name`, or a part of it.
    fn change_of(&self, name: &str, bindings: &Bindings) -> Change {
        let Some(binding) = bindings.get(name) else {
            return Change::Unknown;
        };
        if binding.is_captured {
            return Change::Captured;
        }
        match self.reference_kind(binding).as_deref() {
            Some("RefMut") => Change::Assign,
            Some(_) => Change::Declare(format!(
                "a `Ref` only reads the value: declare `{name}` as a `RefMut`"
            )),
            None if binding.mutable => Change::Assign,
            None if name == "self" => {
                Change::Declare("declare the method receiver as `&mut self`".to_string())
            }
            None => Change::Declare(make_mutable(name, Some(binding))),
        }
    }

    /// `Ref` or `RefMut` when the binding is a reference.
    fn reference_kind(&self, binding: &Binding) -> Option<String> {
        let ty = self.normalize_type(&binding.ty);
        is_reference_type(&ty).then(|| base_type_name(&ty).to_string())
    }

    /// The type whose field `base.field` is: `base` can be a reference to it.
    pub(super) fn type_with_fields(&self, base: &ir::Expr) -> String {
        let ty = self.expr_types.get(&base.node);
        let ty = ty.map(|ty| self.normalize_type(ty)).unwrap_or_default();
        self.reference_target(&ty).unwrap_or(ty)
    }

    fn check_assigned_binding(
        &mut self,
        target: &str,
        path: &[ir::PlaceProjection],
        span: crate::span::Span,
        bindings: &Bindings,
    ) {
        let Some(binding) = bindings.get(target) else {
            return;
        };
        if binding.origin == Origin::OutsideContract {
            let place = ir::render_place(target, path);
            let change = format!("this changes '{place}'");
            return self.report_change_in_contract(change, (target, binding), span);
        }
        // The type checker reports a write through a `Ref` (`E1298`).
        let is_through_reference = !path.is_empty() && self.reference_kind(binding).is_some();
        if binding.mutable || is_through_reference {
            return;
        }
        let place = ir::render_place(target, path);
        let message = if target == "self" {
            format!("cannot assign to '{place}': the method receiver is not `&mut self`")
        } else if binding.origin == Origin::Parameter {
            format!("cannot assign to '{place}': '{target}' is a parameter")
        } else if binding.origin == Origin::Pattern {
            format!("cannot assign to '{place}': '{target}' is not a `let mut` binding")
        } else if path.is_empty() {
            format!(
                "cannot assign to immutable binding '{target}'; declare it as `let mut {target}`"
            )
        } else {
            format!(
                "cannot assign to '{place}': binding '{target}' is immutable; declare it as `let mut {target}`"
            )
        };
        let help = if target == "self" {
            "declare the method receiver as `&mut self` to update the caller's value".to_string()
        } else if self.reference_kind(binding).as_deref() == Some("RefMut") {
            "`*` writes the value behind a reference: `*name = value`".to_string()
        } else if binding.origin == Origin::Parameter {
            change_parameter(target, &binding.ty)
        } else if binding.origin == Origin::Pattern {
            change_copy(target)
        } else {
            "use `let mut` for bindings that are reassigned".to_string()
        };
        self.diagnostics
            .push(Diagnostic::error("E1266", message, self.file, span).with_help(help));
    }

    fn check_mutable_borrow(
        &mut self,
        root: &str,
        place: &str,
        span: crate::span::Span,
        bindings: &Bindings,
    ) {
        let binding = bindings.get(root);
        if let Some(binding) = binding.filter(|it| it.origin == Origin::OutsideContract) {
            let change = format!("`&mut` lets other code change '{place}'");
            return self.report_change_in_contract(change, (root, binding), span);
        }
        let reference = binding.and_then(|binding| self.reference_kind(binding));
        let (message, help) = match reference.filter(|_| place != root).as_deref() {
            Some("RefMut") => return,
            Some(_) => (
                format!("cannot take mutable borrow through '{root}', which is a `Ref`"),
                format!("a `Ref` only reads the value: declare `{root}` as a `RefMut`"),
            ),
            None if binding.is_some_and(|binding| binding.mutable) => return,
            None => (
                format!("cannot take mutable borrow of immutable binding '{root}'"),
                make_mutable(root, binding),
            ),
        };
        self.diagnostics
            .push(Diagnostic::error("E1267", message, self.file, span).with_help(help));
    }

    /// An assignment to a field checks the invariants of the structs around it.
    /// One through a reference to the field does not know them.
    fn check_invariants_around(
        &mut self,
        borrowed: &ir::Expr,
        place: &str,
        span: crate::span::Span,
    ) {
        let mut found = None;
        for (base, _) in ir::fields_around(borrowed) {
            let ty = self.type_with_fields(base);
            let change = format!("cannot take a mutable borrow of '{place}'");
            if self.refuse_change_of_part(&ty, change, span) {
                return;
            }
            let info = self.resolution.structs.get(base_type_name(&ty));
            if info.is_some_and(|info| info.invariant.is_some()) {
                found = self.borrowed_path(base).map(|(_, around)| (around, ty));
            }
        }
        let Some((around, ty)) = found else {
            return;
        };
        self.diagnostics.push(
            Diagnostic::error(
                "E1335",
                format!(
                    "cannot take mutable borrow of '{place}': '{ty}' has an invariant, and a change through the reference would not check it"
                ),
                self.file,
                span,
            )
            .with_help(format!(
                "assign to '{place}', or lend the whole value: `&mut {around}`"
            )),
        );
    }

    /// A `&mut self` method call updates its receiver, so a receiver that is a
    /// place must be mutable. One that is not a place (a call result) is a
    /// temporary.
    fn check_mutable_receiver_call(
        &mut self,
        call: &ir::Expr,
        callee: &ir::Expr,
        args: &[ir::Expr],
        bindings: &Bindings,
    ) {
        let Some(receiver_call) = self.mutable_receiver_calls.get(&call.node).cloned() else {
            return;
        };
        let receiver = receiver_call.receiver(callee, args);
        let Some((root, place)) = receiver.and_then(|place| self.borrowed_path(place)) else {
            return;
        };
        let Some(binding) = bindings.get(root) else {
            return;
        };
        if receiver.is_some_and(|receiver| self.refuse_length_borrow(receiver, &place, call.span)) {
            return;
        }
        let method = &receiver_call.method;
        if let Some(receiver) = receiver {
            let change = format!("cannot call `&mut self` method '{method}' on '{place}'");
            if self.refuse_change_inside(receiver, change, call.span) {
                return;
            }
        }
        if binding.origin == Origin::OutsideContract {
            let change = format!("the `&mut self` method '{method}' can change '{place}'");
            return self.report_change_in_contract(change, (root, binding), call.span);
        }
        let (why, help) = match self.reference_kind(binding).as_deref() {
            Some("RefMut") => return,
            Some(_) => (
                format!("'{root}' is a `Ref`"),
                format!("a `Ref` only reads the value: declare `{root}` as a `RefMut`"),
            ),
            None if binding.mutable => return,
            None if root == "self" => (
                format!("binding '{root}' is immutable"),
                "declare the method receiver as `&mut self` to update the caller's value"
                    .to_string(),
            ),
            None => (
                format!("binding '{root}' is immutable"),
                make_mutable(root, Some(binding)),
            ),
        };
        self.diagnostics.push(
            Diagnostic::error(
                "E1266",
                format!("cannot call `&mut self` method '{method}' on '{place}': {why}"),
                self.file,
                call.span,
            )
            .with_help(help),
        );
    }

    /// The variable at the start of a place, and the place as text. `None` when
    /// `expr` is not a place.
    pub(super) fn borrowed_path<'e>(&self, expr: &'e ir::Expr) -> Option<(&'e str, String)> {
        let (base, step) = match &expr.kind {
            ir::ExprKind::Var(name) => return Some((name, name.clone())),
            ir::ExprKind::FieldAccess { base, field } => (base.as_ref(), field.as_str()),
            _ if !self.vec_elements.contains(&expr.node) => return None,
            _ => (ir::element_access(expr)?.0, ELEMENT_STEP),
        };
        let (root, place) = self.borrowed_path(base)?;
        let prefix = place.starts_with('*');
        Some((root, render_field_access(&place, prefix, step)))
    }
}
