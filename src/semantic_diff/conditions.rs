//! What `liyana diff --semantic` compares of the conditions of newtypes and refinement types.
//!
//! A condition that allows less breaks the code that makes values, and one that allows
//! more breaks the code that relies on it. When both conditions have known ranges, their
//! values are compared and not their texts, so `0 < self` and `self >= 1` are equal, and a
//! constant with a new value is a change.

use std::collections::BTreeMap;

use crate::ast;
use crate::condition_ranges::{is_part_of, Base, Condition, Range};
use crate::const_eval::{eval_expr, fit_to_slot, ConstLookup, ConstValue, NumKind};
use crate::{ir, ir_builder};

/// How many constants can stand behind each other.
const MAX_DEPTH: usize = 64;

/// The invariant of a struct or the condition of a type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Invariant {
    pub(super) text: Option<String>,
    /// The values that a condition allows, when they are known.
    pub(super) values: Option<Vec<Range>>,
}

impl Invariant {
    /// Whether `new` breaks callers, and what it allows. Nothing when both are the same.
    pub(super) fn change(&self, new: &Self) -> Option<(bool, &'static str)> {
        let known = self.values.as_ref().zip(new.values.as_ref());
        if self.text == new.text && known.is_none_or(|(old, new)| old == new) {
            return None;
        }
        Some(match (&self.text, &new.text, known) {
            (None, _, _) => (true, "allows_less"),
            (_, None, _) => (true, "allows_more"),
            (_, _, None) => (true, "condition_changed"),
            (_, _, Some((old, new))) => match (is_part_of(new, old), is_part_of(old, new)) {
                (true, true) => (false, "same_values"),
                (true, false) => (true, "allows_less"),
                (false, true) => (true, "allows_more"),
                (false, false) => (true, "allows_others"),
            },
        })
    }
}

/// The values that the conditions in `program` allow, by the name of the type. Only the
/// constants of the same file are known.
pub(super) fn allowed_values(program: &ast::Program) -> BTreeMap<String, Vec<Range>> {
    let has_condition = |item: &ast::Item| {
        matches!(item, ast::Item::Struct(def)
            if def.shape.is_one_value() && def.invariant.is_some())
    };
    if !program.items.iter().any(has_condition) {
        return BTreeMap::new();
    }
    let program = ir_builder::build(program);
    let types = program.types.iter();
    let types = types.map(|ty| (ty.id, ty.repr.as_str())).collect();
    let constants = program.items.iter().filter_map(|item| match item {
        ir::Item::Function(func) => {
            let name = ast::decode_internal_const(&func.name)?;
            Some((name, func))
        }
        _ => None,
    });
    let constants = Constants {
        types,
        by_name: constants.collect(),
    };
    let values = program.items.iter().filter_map(|item| match item {
        ir::Item::Struct(def) if def.shape.is_one_value() => {
            Some((def.name.clone(), constants.values_of(def)?))
        }
        _ => None,
    });
    values.collect()
}

struct Constants<'p> {
    types: BTreeMap<ir::TypeId, &'p str>,
    by_name: BTreeMap<&'p str, &'p ir::Function>,
}

impl Constants<'_> {
    fn values_of(&self, def: &ir::StructDef) -> Option<Vec<Range>> {
        let base = Base::from_type_name(self.types.get(&def.fields.first()?.ty)?)?;
        let condition = Condition::of(def.invariant.as_ref()?)?;
        if matches!(base, Base::Number(NumKind::Float(_))) && condition.can_allow_nan() {
            // The ranges do not say whether it does.
            return None;
        }
        let values = condition.ranges(base, &mut |expr, kind| {
            eval_expr(expr, kind, &mut |expr| self.look_up(expr, 0))
        });
        values.ok()?
    }

    fn look_up(&self, expr: &ir::Expr, depth: usize) -> ConstLookup {
        let ir::ExprKind::Var(name) = &expr.kind else {
            return ConstLookup::Unknown;
        };
        let constant = self.by_name.get(name.as_str());
        match constant.filter(|_| depth < MAX_DEPTH) {
            Some(constant) => self
                .value(constant, depth)
                .map_or(ConstLookup::Failed, ConstLookup::Value),
            None => ConstLookup::Unknown,
        }
    }

    fn value(&self, constant: &ir::Function, depth: usize) -> Option<ConstValue> {
        let kind = NumKind::from_type_name(self.types.get(&constant.ret_type)?);
        let expr = constant.body.tail.as_ref()?;
        let value = eval_expr(expr, kind, &mut |expr| self.look_up(expr, depth + 1));
        fit_to_slot(value.ok()??, kind, expr.span).ok()
    }
}
