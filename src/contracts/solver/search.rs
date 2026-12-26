//! Examples without the solver: a few simple values for each parameter.
//!
//! Like an example of the solver, one counts only when a run of the function with it
//! breaks the clause.

use super::evaluate::{first_broken, Value};
use super::program::{Data, Type, TypeArgs, TypedProgram};
use super::BrokenExample;
use crate::ast::IntPatternValue as ExactInt;
use crate::const_eval::ConstValue;
use crate::contracts::values::IntRange;
use crate::ir;
use crate::ownership::visit_expr;
use crate::typecheck::TypecheckOutput;

/// The most values for a parameter or for a part of one.
const MAX_VALUES: usize = 40;
/// The most runs for one function.
const MAX_RUNS: usize = 1_000;
/// How deep the parts of a value get values of their own.
const MAX_DEPTH: usize = 3;

/// The `ensures` clauses of `func` that some simple arguments break, each with the first
/// example. `func` only has clauses and no code.
pub(in crate::contracts) fn simple_examples<'p>(
    program: &'p ir::Program,
    checked: &'p TypecheckOutput,
    func: &'p ir::Function,
) -> Vec<(&'p ir::Expr, BrokenExample)> {
    let program = TypedProgram::new(program, checked);
    let mut numbers = vec![0, 1, -1];
    let mut names = Vec::new();
    for clause in func.requires.iter().chain(&func.ensures) {
        visit_expr(clause, &mut |expr| {
            if let ir::ExprKind::Var(name) = &expr.kind {
                names.push(name.clone());
            }
            if let Some(value) = known_number(&program, expr) {
                for value in [value, value.saturating_neg()] {
                    numbers.extend([value, value.saturating_sub(1), value.saturating_add(1)]);
                }
            }
        });
    }
    // Small numbers are easier to read.
    numbers.sort_by_key(|number| (number.unsigned_abs(), *number < 0));
    numbers.dedup();

    let is_used = |param: &ir::Param| names.contains(&param.name);
    let params = func.params.iter().map(|param| match is_used(param) {
        true => {
            let ty = program.type_with_id(param.ty, &TypeArgs::new());
            values_of(&program, &ty, &numbers, MAX_DEPTH)
        }
        false => vec![Value::Any],
    });
    let params: Vec<_> = params.collect();
    let mut found: Vec<(&ir::Expr, BrokenExample)> = Vec::new();
    for args in choices(&params, MAX_RUNS) {
        let Some(broken) = first_broken(&program, func, args.clone()) else {
            continue;
        };
        if found
            .iter()
            .any(|(clause, _)| std::ptr::eq(*clause, broken.clause))
        {
            continue;
        }
        let shown = func.params.iter().zip(&args);
        let shown = shown.filter_map(|(param, value)| Some((param.name.clone(), value.text()?)));
        let example = BrokenExample {
            args: shown.collect(),
            values: Vec::new(),
            result: None,
            arguments: args,
        };
        found.push((broken.clause, example));
    }
    found
}

/// The number that a literal or a constant stands for.
pub(super) fn known_number(program: &TypedProgram, expr: &ir::Expr) -> Option<i128> {
    if let Some(ConstValue::Int { value, .. }) = program.constant_of_type(expr.node) {
        return value.to_i128();
    }
    match &expr.kind {
        ir::ExprKind::Int(value, _) => i128::try_from(*value).ok(),
        ir::ExprKind::Var(name) => match &program.constant(name)?.value.kind {
            ir::ExprKind::Int(value, _) => i128::try_from(*value).ok(),
            _ => None,
        },
        _ => None,
    }
}

fn values_of(program: &TypedProgram, ty: &Type, numbers: &[i128], depth: usize) -> Vec<Value> {
    let part = |ty: &Type| match depth {
        0 => vec![Value::Any],
        _ => values_of(program, ty, numbers, depth - 1),
    };
    let mut values = match ty {
        Type::Int(kind) => {
            let limits = IntRange::of_kind(*kind);
            let ends = [limits.lower, limits.upper].into_iter().flatten();
            let numbers = numbers.iter().copied();
            let numbers = numbers.filter(|it| IntRange::exactly(*it).is_within(limits));
            let mut numbers: Vec<_> = numbers.take(MAX_VALUES - 2).collect();
            for end in ends.filter(|_| kind.bits <= 64) {
                if !numbers.contains(&end) {
                    numbers.push(end);
                }
            }
            let numbers = numbers.into_iter();
            let value = |value: i128| ExactInt::new(value < 0, value.unsigned_abs());
            numbers
                .map(|number| Value::Int {
                    value: value(number),
                    kind: *kind,
                })
                .collect()
        }
        Type::Bool => vec![Value::Bool(false), Value::Bool(true)],
        Type::Unit => vec![Value::Unit],
        Type::Data(name) => match program.data(name) {
            Data::Struct { fields, .. } => {
                let parts: Vec<_> = fields.iter().map(|(_, ty)| part(ty)).collect();
                let names = || fields.iter().map(|(name, _)| name.clone());
                let values = choices(&parts, MAX_VALUES).into_iter();
                values
                    .map(|values| Value::Struct {
                        ty: name.clone(),
                        fields: names().zip(values).collect(),
                    })
                    .collect()
            }
            Data::Enum(variants) => {
                let mut values = Vec::new();
                for (index, (variant, ty)) in variants.iter().enumerate() {
                    let payloads = match ty {
                        Some(ty) => part(ty).into_iter().map(|it| Some(Box::new(it))).collect(),
                        None => vec![None],
                    };
                    values.extend(payloads.into_iter().map(|payload| Value::Enum {
                        ty: name.clone(),
                        name: variant.to_string(),
                        variant: index,
                        payload,
                    }));
                }
                values
            }
        },
        Type::Never | Type::Other(_) => vec![Value::Any],
    };
    values.truncate(MAX_VALUES);
    values
}

/// Up to `limit` ways to take one of the values for each part, those near the start of
/// each list first.
pub(in crate::contracts) fn choices(parts: &[Vec<Value>], limit: usize) -> Vec<Vec<Value>> {
    if parts.iter().any(Vec::is_empty) {
        return Vec::new();
    }
    // The ways where the places in the lists add up to `sum`.
    fn add(
        parts: &[Vec<Value>],
        sum: usize,
        limit: usize,
        start: &mut Vec<Value>,
        found: &mut Vec<Vec<Value>>,
    ) {
        if found.len() >= limit {
            return;
        }
        let Some((first, rest)) = parts.split_first() else {
            if sum == 0 {
                found.push(start.clone());
            }
            return;
        };
        let most_of_rest: usize = rest.iter().map(|it| it.len() - 1).sum();
        for (index, value) in first.iter().enumerate().take(sum + 1) {
            if sum - index > most_of_rest {
                continue;
            }
            start.push(value.clone());
            add(rest, sum - index, limit, start, found);
            start.pop();
        }
    }
    let most: usize = parts.iter().map(|it| it.len() - 1).sum();
    let mut found = Vec::new();
    for sum in 0..=most {
        add(parts, sum, limit, &mut Vec::new(), &mut found);
    }
    found
}
