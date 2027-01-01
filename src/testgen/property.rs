//! The strategy `property`: one test with random arguments that `requires` accepts.
//!
//! A property cannot refuse a value. With a check in its body, a test for `n >= 1000`
//! would skip nearly all values and pass without a call. So a part of `requires` that
//! limits one parameter becomes the condition of a type, and `liyana test` makes only values
//! that the type allows. A clause that no such type can have is an error with the reason.

use std::collections::BTreeMap;

use anyhow::bail;

use super::render::{short, Arguments, Test};
use super::strategies::{
    check_can_be_called, end_note, no_ensures_note, search, Suite, PROPERTY_NAME,
};
use super::target::Target;
use crate::ast::BinOp;
use crate::condition_ranges::{Base, Condition};
use crate::contracts::rename_params;
use crate::contracts::solver::evaluate::End;
use crate::contracts::text;
use crate::ir;
use crate::type_names::written;

/// The property that calls `func` with every kind of accepted arguments.
pub(super) fn property_suite<'t>(
    target: &'t Target<'t>,
    func: &'t ir::Function,
) -> anyhow::Result<Suite<'t>> {
    check_can_be_called(func)?;
    let name = &func.name;
    if func.params.is_empty() {
        bail!("`{name}` has no parameters, so a property has nothing to choose for it");
    }
    let conditions = match conditions(target, func) {
        Ok(conditions) => conditions,
        Err(reason) => bail!(
            "`liyana testgen` writes no property for `{name}`: {reason}. The strategy `boundary` \
             looks for arguments that such a clause accepts"
        ),
    };

    let mut declarations = Vec::new();
    let mut params = Vec::new();
    let mut type_names = Vec::new();
    for param in &func.params {
        let ty = target.program.name_with_id(param.ty, &target.type_args);
        let ty = written(&ty);
        let owner = target.owner_name(param);
        let Some(parts) = conditions.get(param.name.as_str()) else {
            let words = ty.split(|c: char| !c.is_alphanumeric() && c != '_');
            type_names.extend(words.map(str::to_string));
            params.push(format!("{owner}: {ty}"));
            continue;
        };
        let own = format!("Tested{}{}", camel(&target.label), camel(&param.name));
        let parts = parts.join(" && ");
        declarations.push((own.clone(), format!("type {own} = {ty} where {parts};")));
        params.push(format!("{owner}: {own}"));
    }
    let comment = match conditions.is_empty() {
        true => "Random arguments.",
        false => "Random arguments that `requires` accepts.",
    };

    let mut notes = Vec::from_iter(no_ensures_note(func));
    notes.extend(failing_note(target, func));
    let args = Arguments::Parameters(conditions.into_keys().collect());
    let tests = move |home| {
        vec![Test {
            comment: comment.to_string(),
            name: PROPERTY_NAME.to_string(),
            expects_panic: false,
            params: params.join(", "),
            lines: target.call(func, &args, home, true),
        }]
    };
    Ok(Suite {
        tests: Box::new(tests),
        values: Vec::new(),
        declarations,
        type_names,
        notes,
    })
}

/// The conditions of the types for the parameters that `requires` limits, about `self`. The
/// error says which clause cannot be one.
fn conditions<'f>(
    target: &Target,
    func: &'f ir::Function,
) -> Result<BTreeMap<&'f str, Vec<String>>, String> {
    let mut conditions = BTreeMap::<_, Vec<_>>::new();
    let mut parts = Vec::new();
    func.requires
        .iter()
        .for_each(|clause| parts_of(clause, &mut parts));
    for part in parts {
        let clause = match target.has_text(part) {
            true => short(target.text(part.span)),
            false => short(&text::expr(part)),
        };
        let mut condition = part.clone();
        let names = rename_params(&mut condition, &[]);
        let mut params = func.params.iter().filter(|it| names.contains(&it.name));
        let Some(param) = params.next() else {
            // It is the same for all arguments.
            continue;
        };
        if let Some(other) = params.next() {
            return Err(format!(
                "`{clause}` limits `{}` and `{}` together, and a property chooses each argument \
                 alone",
                param.name, other.name
            ));
        }
        let ty = target.program.name_with_id(param.ty, &target.type_args);
        if Base::from_type_name(&ty).is_none() || target.owner_name(param) != param.name {
            return Err(format!(
                "`{clause}` limits `{}` of the type `{}`, and only a number, a `Char` or a `Bool` \
                 can have a condition here",
                param.name,
                written(&ty)
            ));
        }
        let to_self = [(param.name.clone(), "self".to_string())];
        rename_params(&mut condition, &to_self);
        if Condition::of(&condition).is_none() {
            return Err(format!(
                "`{clause}` does more than compare `{}` with constants",
                param.name
            ));
        }
        let condition = match &condition.kind {
            ir::ExprKind::Binary { op: BinOp::Or, .. } => format!("({})", text::expr(&condition)),
            _ => text::expr(&condition),
        };
        let own = conditions.entry(param.name.as_str()).or_default();
        own.push(condition);
    }
    Ok(conditions)
}

/// The parts of `a && b && c`.
fn parts_of<'e>(expr: &'e ir::Expr, parts: &mut Vec<&'e ir::Expr>) {
    match &expr.kind {
        ir::ExprKind::Binary {
            op: BinOp::And,
            lhs,
            rhs,
        } => {
            parts_of(lhs, parts);
            parts_of(rhs, parts);
        }
        _ => parts.push(expr),
    }
}

/// Arguments that the search of the other strategies knows, when `func` fails for them.
fn failing_note(target: &Target, func: &ir::Function) -> Option<String> {
    // It has no value for some types that `Arbitrary` has values for.
    let search = search(target, func).ok()?;
    let mut tried = search.tried.iter().filter(|it| it.is_accepted());
    let failing = tried.find(|it| {
        let end = &it.observed.end;
        matches!(end, Some(End::Broken(_) | End::Panicked | End::TooLong))
    })?;
    let test = format!(
        "`test_{}_property_{PROPERTY_NAME}` can fail now",
        target.label
    );
    end_note(target, func, &search, failing, &test)
}

/// `free_percent` as `FreePercent`.
fn camel(name: &str) -> String {
    let words = name.split('_').map(|word| {
        let mut chars = word.chars();
        let first = chars.next().map(|it| it.to_ascii_uppercase());
        first.into_iter().chain(chars).collect::<String>()
    });
    words.collect()
}
