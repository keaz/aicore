//! `type Port = Int where 1 <= self;`: a type whose values are also values of its base.
//!
//! A value of `Port` becomes an `Int` where the program needs one: at a place with a known
//! type, as an operand, and for a method that `Port` does not have. The checker records
//! each such expression, and the driver writes `port.0` there. So the passes after the
//! check know no conversion: they see that the program reads the value inside.
//!
//! The other way needs a check, so only `Port(..)` and `Port::try_new(..)` make a `Port`.

use std::sync::Arc;

use super::*;
use crate::ast::StructShape;
use crate::condition_ranges::{Allowed, Base, Condition, Range};
use crate::const_eval;

/// Why nothing can make the values of a type with such a condition by chance.
pub(super) const CONDITION_WITHOUT_RANGES: &str =
    "its condition does more than compare a number, a `Char` or a `Bool` with constants";

/// The types that a condition can stand on. Nobody can change a value of them from
/// inside, so a condition that holds once holds as long as the value lives.
fn can_have_condition(ty: &str) -> bool {
    numeric_kind(ty).is_some() || matches!(ty, "Bool" | "Char" | "String")
}

/// The refinement types of a program, and where it reads the value inside.
#[derive(Debug, Default)]
pub(super) struct Refinements {
    /// Whether the program has a refinement type.
    pub(super) are_used: bool,
    /// See `TypecheckOutput::refinement_reads`.
    pub(super) reads: BTreeMap<ir::NodeId, ir::NodeId>,
    /// The modules and names of the types whose condition has an error.
    wrong_conditions: BTreeSet<(Option<String>, String)>,
    /// See `TypecheckOutput::allowed_values`.
    pub(super) allowed: BTreeMap<ir::SymbolId, Vec<Range>>,
    /// The type with a condition, and its base, whose value each read gives. `None` when
    /// two checks of an expression found two types.
    owners: BTreeMap<ir::NodeId, Option<(ir::SymbolId, Base)>>,
}

impl Refinements {
    pub(super) fn of(program: &ir::Program) -> Self {
        let is_refined = |item: &ir::Item| matches!(item, ir::Item::Struct(def) if def.shape == StructShape::Refined);
        Self {
            are_used: program.items.iter().any(is_refined),
            reads: BTreeMap::new(),
            wrong_conditions: BTreeSet::new(),
            allowed: BTreeMap::new(),
            owners: BTreeMap::new(),
        }
    }

    /// See `TypecheckOutput::allowed_at`.
    pub(super) fn allowed_at(&self) -> BTreeMap<ir::NodeId, Arc<Allowed>> {
        let mut of_types = BTreeMap::new();
        let reads = self.owners.iter().filter_map(|(read, owner)| {
            let (symbol, base) = (*owner)?;
            let ranges = self.allowed.get(&symbol)?;
            let allowed = of_types.entry(symbol).or_insert_with(|| {
                let ranges = ranges.clone();
                Arc::new(Allowed { base, ranges })
            });
            Some((*read, allowed.clone()))
        });
        reads.collect()
    }
}

impl Checker<'_> {
    /// Notes that the condition of `def` has an error. `Port::try_new` has the condition
    /// in its body, which would give the same error again.
    pub(super) fn note_wrong_condition(&mut self, def: &ir::StructDef) {
        let key = (self.current_module.clone(), def.name.clone());
        self.refinements.wrong_conditions.insert(key);
    }

    /// Whether `func` is `Port::try_new` for a condition with an error.
    pub(super) fn has_wrong_condition(&self, func: &ir::Function) -> bool {
        let conditions = &self.refinements.wrong_conditions;
        let owner = func.name.rsplit_once("::").map(|(owner, _)| owner);
        let is_wrong = |owner: &str| {
            conditions.contains(&(self.current_module.clone(), owner.to_string()))
                && crate::ir_builder::is_generated_try_new(func, self.program)
        };
        !conditions.is_empty() && owner.is_some_and(is_wrong)
    }

    /// `Percent` when `Percent::try_new` with the name `function` is from the compiler.
    pub(super) fn owner_of_try_new<'n>(&self, function: &'n str) -> Option<&'n str> {
        let owner = function.strip_suffix(crate::ir_builder::TRY_NEW)?;
        let owner = owner.strip_suffix("::")?;
        let mut items = self.program.items.iter();
        let is_generated = items.any(|item| {
            matches!(item, ir::Item::Function(func) if func.name == function
                && crate::ir_builder::is_generated_try_new(func, self.program))
        });
        is_generated.then_some(owner)
    }

    /// `Int` for the refinement type `Port`, and `None` for each other type.
    pub(super) fn refined_base(&self, ty: &str) -> Option<String> {
        if !self.refinements.are_used || plain_type_name(ty).is_some() {
            return None;
        }
        let ty = self.normalize_type(ty);
        let info = self.core_struct(&ty)?;
        if info.shape != StructShape::Refined {
            return None;
        }
        let base = self.types.get(info.fields.get("0")?)?;
        let base = self.normalize_type(base);
        can_have_condition(&base).then_some(base)
    }

    /// The base when `ty` is a refinement type, and else `ty`.
    pub(super) fn base_or_self(&self, ty: &str) -> String {
        self.refined_base(ty).unwrap_or_else(|| ty.to_string())
    }

    /// The type of `expr`, which has the type `ty`, at a place where the program expects
    /// `expected`.
    pub(super) fn widened_type(
        &mut self,
        expr: &ir::Expr,
        ty: String,
        expected: Option<&str>,
    ) -> String {
        let Some(base) = self.refined_base(&ty) else {
            return ty;
        };
        let fits = expected.is_some_and(|expected| {
            let expected = self.normalize_type(expected);
            can_have_condition(&expected) && self.types_compatible(&expected, &base)
        });
        if fits {
            return self.read_refined(self.node_of_value(expr), &ty, base);
        }
        // An earlier check of the expression had another type in mind.
        let node = self.node_of_value(expr);
        self.refinements.reads.remove(&node);
        ty
    }

    /// The type of the operand `expr`, which has the type `ty`: no operator is one of a
    /// refinement type.
    pub(super) fn operand_type(&mut self, expr: &ir::Expr, ty: String) -> String {
        match self.refined_base(&ty) {
            Some(base) => self.read_refined(self.node_of_value(expr), &ty, base),
            None => ty,
        }
    }

    /// Notes that the program reads the value of type `base` inside of the expression with
    /// the node `node` and the type `ty`.
    fn read_refined(&mut self, node: ir::NodeId, ty: &str, base: String) -> String {
        if !self.refinements.reads.contains_key(&node) {
            let read = self.synthetic_node();
            self.refinements.reads.insert(node, read);
            match plain_type_name(&base) {
                Some(name) => self.plain_expr_types.push((read, name)),
                None => {
                    self.expr_types.insert(read, base.clone());
                }
            }
        }
        if let Some(read) = self.refinements.reads.get(&node).copied() {
            self.note_owner(read, ty, &base);
        }
        base
    }

    /// Notes that the expression with the node `read` gives the value inside of one with
    /// the type `ty`. Each such value fulfills the condition of `ty`: only the constructor
    /// makes one, and no code can change it.
    pub(super) fn note_owner(&mut self, read: ir::NodeId, ty: &str, base: &str) {
        let Some(base) = Base::from_type_name(&self.normalize_type(base)) else {
            return;
        };
        let owner = self.core_struct(&self.normalize_type(ty));
        let owner = owner.filter(|it| it.shape.is_one_value() && it.invariant.is_some());
        let owner = owner.map(|it| (it.symbol, base));
        let known = self.refinements.owners.entry(read).or_insert(owner);
        if *known != owner {
            *known = None;
        }
    }

    /// The node of the value of `expr`, behind the reference when the code around it
    /// reads through one.
    pub(super) fn node_of_value(&self, expr: &ir::Expr) -> ir::NodeId {
        let read = self.dereferences.get(&expr.node);
        read.copied().unwrap_or(expr.node)
    }

    /// Each path of `expr` that ends with a refinement type gives the value inside when
    /// the whole expression has the type `ty`.
    pub(super) fn widen_paths(&mut self, expr: &ir::Expr, ty: &str) {
        if !self.refinements.are_used {
            return;
        }
        let ends: Vec<_> = match &expr.kind {
            ir::ExprKind::If {
                then_block,
                else_block,
                ..
            } => { [then_block, else_block].into_iter() }
                .filter_map(|block| block.tail.as_deref())
                .collect(),
            ir::ExprKind::Match { arms, .. } => arms.iter().map(|arm| &arm.body).collect(),
            _ => return,
        };
        let nodes = ends.into_iter().map(|end| self.node_of_value(end));
        self.widen_values(nodes.collect(), ty);
    }

    /// Those of the expressions `values` that have a refinement type give the value
    /// inside when `ty` is the type that the program gives them.
    pub(super) fn widen_values(&mut self, values: Vec<ir::NodeId>, ty: &str) {
        if !self.refinements.are_used || !can_have_condition(&self.normalize_type(ty)) {
            return;
        }
        for node in values {
            let found = self.expr_types.get(&node).cloned();
            let Some(ty) = found else {
                continue;
            };
            if let Some(base) = self.refined_base(&ty) {
                self.read_refined(node, &ty, base);
            }
        }
    }

    /// `max(port, 3)`: a number is no `Port`, so the type parameter stands for the base,
    /// when the arguments themselves have its type.
    pub(super) fn widen_for_literals(
        &self,
        sig: &FnSig,
        written: &BTreeMap<String, String>,
        bindings: &mut BTreeMap<String, String>,
    ) {
        if !self.refinements.are_used {
            return;
        }
        for (generic, bound) in bindings {
            let Some(base) = self.refined_base(bound) else {
                continue;
            };
            let is_inside =
                |param: &String| param != generic && type_uses_generic_param(param, generic);
            if !written.contains_key(generic) && !sig.params.iter().any(is_inside) {
                *bound = base;
            }
        }
    }

    /// The type of the receiver `base` of `.method()`. A method that a refinement type
    /// does not have is one of its base.
    pub(super) fn receiver_type(
        &mut self,
        base: &ir::Expr,
        ty: String,
        method: &str,
        call: &ir::Expr,
    ) -> String {
        if self.refined_base(&ty).is_none() {
            return ty;
        }
        let in_loop = matches!(&call.kind, ir::ExprKind::Call { callee, .. }
            if matches!(&callee.kind, ir::ExprKind::Var(name) if is_loop_helper(name)));
        let normalized = self.normalize_type(&ty);
        let name = format!("{}::{method}", base_type_name(&normalized));
        let has_own = self
            .choose_method(&name, Some(&normalized), in_loop)
            .is_some()
            || !self
                .find_trait_bound_methods(&normalized, method)
                .is_empty()
            || CoreTrait::from_method(method).is_some_and(|core| core.has_receiver());
        match has_own {
            true => ty,
            false => self.operand_type(base, ty),
        }
    }

    /// The first pair of type arguments (expected, found) where only `found` is a
    /// refinement type (`Vec[Int]` and `Vec[Port]`), when nothing else differs.
    pub(super) fn refined_argument_mismatch(
        &self,
        expected: &str,
        found: &str,
    ) -> Option<(String, String)> {
        if !self.refinements.are_used || base_type_name(expected) != base_type_name(found) {
            return None;
        }
        let expected = extract_generic_args(expected)?;
        let found = extract_generic_args(found)?;
        if expected.len() != found.len() {
            return None;
        }
        let mut first = None;
        for (expected, found) in expected.into_iter().zip(found) {
            if self.type_argument_compatible(&expected, &found) {
                continue;
            }
            let base = self.refined_base(&found);
            let pair = match base.filter(|base| self.types_compatible(&expected, base)) {
                Some(_) => (expected, found),
                None => self.refined_argument_mismatch(&expected, &found)?,
            };
            first.get_or_insert(pair);
        }
        first
    }

    /// Reports `n += 1` for an `n` of a refinement type: the result is one of the base,
    /// which nothing has checked.
    pub(super) fn refuse_refined_update(
        &mut self,
        target: &str,
        path: &[ir::PlaceProjection],
        op: BinOp,
        ty: &str,
        span: crate::span::Span,
    ) -> bool {
        let Some(base) = self.refined_base(ty) else {
            return false;
        };
        let place = ir::render_place(target, path);
        let op = crate::const_eval::binary_op_symbol(op);
        let name = Self::unqualified_name(base_type_name(ty)).to_string();
        self.diagnostics.push(
            Diagnostic::error(
                "E1269",
                format!("`{place} {op}= ..` gives '{base}', but '{place}' has the type '{ty}'"),
                self.file,
                span,
            )
            .with_help(format!(
                "make a new value: `{place} = {name}({place} {op} ..)`"
            )),
        );
        self.explain_refined_variable(target, path, ty);
        true
    }

    /// Reports a change of the value inside of a type with a condition: only a new value
    /// is checked. `change` says what the code does with `place`.
    pub(super) fn refuse_change_of_part(
        &mut self,
        ty: &str,
        change: String,
        span: crate::span::Span,
    ) -> bool {
        let ty = self.normalize_type(ty);
        let name = Self::unqualified_name(base_type_name(&ty)).to_string();
        let info = self.core_struct(&ty);
        if !info.is_some_and(|info| info.shape.is_one_value() && info.invariant.is_some()) {
            return false;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E1368",
                format!("{change}: the condition of '{name}' would not be checked"),
                self.file,
                span,
            )
            .with_help(format!(
                "a value of '{name}' never changes; replace it with a new one: `{name}(..)`"
            )),
        );
        true
    }

    /// Reports a call that changes the place `receiver`, when the place is inside of a
    /// value with a condition. `port.bump()` can be a method of the base.
    pub(super) fn refuse_change_inside(
        &mut self,
        receiver: &ir::Expr,
        change: String,
        span: crate::span::Span,
    ) -> bool {
        let node = self.node_of_value(receiver);
        let mut around = Vec::new();
        if self.refinements.reads.contains_key(&node) {
            around.extend(self.expr_types.get(&node).cloned());
        }
        for (base, _) in ir::fields_around(receiver) {
            around.push(self.type_with_fields(base));
        }
        around
            .into_iter()
            .any(|ty| self.refuse_change_of_part(&ty, change.clone(), span))
    }

    /// Adds to the last error, about a value for the place of type `ty`, how a variable
    /// takes each value of the base.
    pub(super) fn explain_refined_variable(
        &mut self,
        target: &str,
        path: &[ir::PlaceProjection],
        ty: &str,
    ) {
        if let Some(base) = self.refined_base(ty).filter(|_| path.is_empty()) {
            self.help_last_error(&format!(
                "to store each '{base}', declare the variable with this type: `let mut {target}: {base} = ..`"
            ));
        }
    }

    /// `Int` for the pattern `80` of a `Port`: the pattern is one for the value inside.
    pub(super) fn matched_base(&self, pattern: &ir::Pattern, ty: &str) -> Option<String> {
        let is_value = matches!(
            pattern.kind,
            ir::PatternKind::Int(..)
                | ir::PatternKind::Float(_)
                | ir::PatternKind::Bool(_)
                | ir::PatternKind::Char(_)
                | ir::PatternKind::String(_)
                | ir::PatternKind::Range { .. }
        ) || self.is_constant_pattern(pattern, ty);
        is_value.then(|| self.refined_base(ty))?
    }

    /// Code generation gets `Port(80)` in place of the pattern `80`.
    pub(super) fn rewrite_value_pattern(&mut self, pattern: &ir::Pattern, ty: &str) {
        let value = ir::Pattern {
            node: self.synthetic_node(),
            ..pattern.clone()
        };
        let rewritten = ir::Pattern {
            node: pattern.node,
            kind: ir::PatternKind::Struct {
                name: base_type_name(ty).to_string(),
                fields: vec![ir::StructPatternField {
                    name: "0".to_string(),
                    pattern: value,
                }],
                has_rest: false,
            },
            span: pattern.span,
        };
        self.pattern_rewrites.insert(pattern.node, rewritten);
    }

    /// Reports a base that a refinement type or a newtype with a condition cannot have.
    /// Returns whether the condition can be checked.
    pub(super) fn check_condition_base(&mut self, def: &ir::StructDef) -> bool {
        let [value] = def.fields.as_slice() else {
            return true;
        };
        if !def.shape.is_one_value() || def.invariant.is_none() {
            return true;
        }
        let written = self.types.get(&value.ty).cloned().unwrap_or_default();
        let ty = self.normalize_type(&written);
        if can_have_condition(&ty) || contains_unresolved_type(&ty) {
            return true;
        }
        let shown = crate::formatter::format_type_repr(&written);
        let (why, help) = if self
            .core_struct(&ty)
            .is_some_and(|it| it.shape.is_one_value())
        {
            (
                "a type with one value itself",
                format!("write the whole condition here, over the value inside of '{shown}'"),
            )
        } else if def.generics.iter().any(|param| param.name == ty) {
            (
                "a type parameter",
                "write one type for each base that the program needs".to_string(),
            )
        } else {
            (
                "a value with parts",
                format!(
                    "take a struct, whose `invariant` the program checks after each change: `struct {} {{ value: {shown} }} invariant ..`",
                    def.name
                ),
            )
        };
        self.diagnostics.push(
            Diagnostic::error(
                "E1367",
                format!(
                    "the condition of '{}' cannot stand on '{shown}', which is {why}: only a number, `Bool`, `Char` and `String` can have one",
                    def.name
                ),
                self.file,
                value.span,
            )
            .with_help(help),
        );
        false
    }

    /// Whether the values of the newtype or refinement type `ty` that fulfill its condition
    /// are known ranges, so that a program can make them by chance.
    pub(super) fn has_known_ranges(&self, ty: &str) -> bool {
        let Some(info) = self.core_struct(ty).filter(|it| it.shape.is_one_value()) else {
            return false;
        };
        let base = info.fields.get("0").and_then(|base| self.types.get(base));
        let base = base.and_then(|base| Base::from_type_name(&self.normalize_type(base)));
        let Some(condition) = info.invariant.as_ref().filter(|_| base.is_some()) else {
            return false;
        };
        // A constant of a type parameter is another one for each type.
        let depends_on_types = !info.generics.is_empty() && {
            let mut has_path = false;
            ir::visit_expr_mut(&mut condition.clone(), &mut |part| {
                has_path |= associated::path_of_type(part).is_some();
            });
            has_path
        };
        !depends_on_types && Condition::of(condition).is_some()
    }

    /// Computes the values that the condition of each type allows, now that the constants
    /// are known: `E4004` when there is none, `E1317` when a constant in it has no value.
    pub(super) fn check_values_of_conditions(&mut self) {
        let program = self.program;
        for (index, item) in program.items.iter().enumerate() {
            let ir::Item::Struct(def) = item else {
                continue;
            };
            if !def.shape.is_one_value() || def.invariant.is_none() {
                continue;
            }
            self.activate_item_file(index);
            self.current_module = Some(self.module_name_for_item(index));
            let key = (self.current_module.clone(), def.name.clone());
            let base = def.fields.first().and_then(|it| self.types.get(&it.ty));
            let base = base.and_then(|base| Base::from_type_name(&self.normalize_type(base)));
            let condition = self.recorded_invariant(&def.name);
            let (Some(base), Some(condition)) = (base, condition) else {
                continue;
            };
            if self.refinements.wrong_conditions.contains(&key) {
                continue;
            }
            let Some(ranges) = Condition::of(&condition) else {
                continue;
            };
            let ranges = ranges.ranges(base, &mut |expr, kind| {
                const_eval::eval_expr(expr, kind, &mut |expr| {
                    self.look_up_constant(expr, &BTreeMap::new(), &mut Vec::new())
                })
            });
            let shown = def.shape.condition_of(&def.name);
            let error = match ranges {
                // `contracts.rs` reports a condition without values.
                Ok(ranges) => {
                    let ranges = ranges.map(|ranges| (def.symbol, ranges));
                    self.refinements.allowed.extend(ranges);
                    continue;
                }
                Err(error) => Diagnostic::error(
                    "E1317",
                    format!(
                        "{shown} cannot be evaluated at compile time: it {}",
                        error.message()
                    ),
                    self.file,
                    error.span,
                )
                .with_help("change the constant, so that its value is defined and fits its type"),
            };
            self.diagnostics.push(error);
        }
    }

    /// `E1375`: a program can read a value of a refinement type as one of its base, which
    /// has no `drop`.
    pub(super) fn refuse_drop_of_refined(&mut self, ty: &str, span: crate::span::Span) -> bool {
        let Some(base) = self.refined_base(ty) else {
            return false;
        };
        let message =
            format!("`Drop` cannot be implemented for '{ty}', which is a refinement type");
        let help = format!(
            "each '{ty}' is also a value of '{base}'; `newtype {ty} = {base} where ..` makes a type of its own, which can have a `drop`"
        );
        self.diagnostics
            .push(Diagnostic::error("E1375", message, self.file, span).with_help(help));
        true
    }
}
