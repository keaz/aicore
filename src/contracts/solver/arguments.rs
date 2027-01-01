//! The values that `liyana check` passes to a function to see what it does.
//!
//! They are fixed lists without chance: each run on each computer tries the same calls.
//! A shorter and smaller value comes first, so the first call that fails is easy to read.

use std::collections::BTreeSet;

use super::evaluate::Value;
use super::floats::Float;
use super::program::{Data, KnownTypes, Type, TypeArgs, TypedProgram};
use super::search::{choices, known_number};
use crate::ast::IntPatternValue as ExactInt;
use crate::contracts::solver::evaluate::items_of;
use crate::contracts::values::IntRange;
use crate::ir;
use crate::ownership::{base_of, type_args, visit_block, visit_expr};

/// The most values for a parameter, or for a part of one.
const MAX_VALUES: usize = 40;
/// How deep the parts of a value can be.
const MAX_DEPTH: usize = 4;
/// How many of the functions that a function calls give their numbers.
const MAX_CALLEES: usize = 40;
/// The longest list or text whose length is a number of the program.
pub(in crate::contracts) const MAX_LENGTH: i128 = 64;
/// More lengths, for a function that failed in each call with a short value.
const LONG_LENGTHS: [usize; 5] = [5, 10, 16, 64, 300];

/// What the code of a function and of those that it calls compares its values with.
pub(in crate::contracts) struct Known {
    /// The small ones first.
    numbers: Vec<i128>,
    floats: Vec<f64>,
    texts: Vec<String>,
    chars: Vec<char>,
    /// The largest number in the code.
    pub(in crate::contracts) largest: i128,
}

#[derive(Default)]
struct Found {
    numbers: Vec<i128>,
    floats: Vec<f64>,
    texts: Vec<String>,
    chars: Vec<char>,
    callees: Vec<ir::SymbolId>,
}

impl Found {
    fn look_at(&mut self, program: &TypedProgram, func: &ir::Function) {
        let mut visit = |expr: &ir::Expr| {
            self.numbers.extend(known_number(program, expr));
            match &expr.kind {
                ir::ExprKind::Float(value, _) => self.floats.push(*value),
                ir::ExprKind::String(text) => self.texts.push(text.clone()),
                ir::ExprKind::Char(value) => self.chars.push(*value),
                ir::ExprKind::Call { symbol, .. } => {
                    self.callees.extend(program.callee(expr.node, *symbol));
                }
                ir::ExprKind::Match { arms, .. } => {
                    arms.iter().for_each(|arm| self.pattern(&arm.pattern));
                }
                _ => {}
            }
        };
        let clauses = func.requires.iter().chain(&func.ensures);
        clauses.for_each(|clause| visit_expr(clause, &mut visit));
        visit_block(&func.body, &mut visit);
    }

    fn pattern(&mut self, pattern: &ir::Pattern) {
        match &pattern.kind {
            ir::PatternKind::Int(value, _) => self.numbers.extend(value.to_i128()),
            ir::PatternKind::Float(value) => self.floats.push(*value),
            ir::PatternKind::Char(value) => self.chars.push(*value),
            ir::PatternKind::String(text) => self.texts.push(text.clone()),
            ir::PatternKind::Or { patterns } => patterns.iter().for_each(|it| self.pattern(it)),
            ir::PatternKind::Variant { args, .. } => args.iter().for_each(|it| self.pattern(it)),
            _ => {}
        }
    }
}

impl Known {
    /// What the versions of a function know, each one in its program.
    pub(in crate::contracts) fn of_functions(versions: &[(&TypedProgram, &ir::Function)]) -> Self {
        let mut found = Found::default();
        for (program, func) in versions {
            found.callees.clear();
            found.look_at(program, func);
            let mut seen = BTreeSet::from([func.symbol]);
            let mut next = 0;
            // Those of the function itself stay in front.
            while next < found.callees.len() && seen.len() < MAX_CALLEES {
                let symbol = found.callees[next];
                next += 1;
                if seen.insert(symbol) {
                    if let Some(callee) = program.function(symbol) {
                        found.look_at(program, callee);
                    }
                }
            }
        }
        let largest = found.numbers.iter().copied().max().unwrap_or_default();
        let mut numbers = vec![0, 1, -1];
        for number in found.numbers {
            let near = [number, number.saturating_sub(1), number.saturating_add(1)];
            for number in near.into_iter().chain([number.saturating_neg()]) {
                if numbers.len() < MAX_VALUES - 4 && !numbers.contains(&number) {
                    numbers.push(number);
                }
            }
        }
        numbers.sort_by_key(|number| (number.unsigned_abs(), *number < 0));
        let mut floats = vec![0.0, 1.0, -1.0, 0.5];
        for value in found.floats {
            if floats.len() < MAX_VALUES && !floats.contains(&value) {
                floats.push(value);
            }
        }
        let mut texts = ["", "a", "ab", "\u{e9}", "1", "-1", " a "]
            .map(String::from)
            .to_vec();
        for text in found.texts {
            if texts.len() < MAX_VALUES / 2 && !texts.contains(&text) {
                texts.push(text);
            }
        }
        let mut chars = vec!['a', 'b', '0', ' ', '\u{e9}'];
        for value in found.chars {
            if chars.len() < MAX_VALUES && !chars.contains(&value) {
                chars.push(value);
            }
        }
        Self {
            numbers,
            floats,
            texts,
            chars,
            largest,
        }
    }

    /// The lengths for lists and texts.
    fn lengths(&self, is_long: bool) -> Vec<usize> {
        let own = self.numbers.iter().copied();
        let own = own.filter(|it| (0..=MAX_LENGTH).contains(it));
        let mut lengths = vec![0, 1, 2, 3];
        lengths.extend(own.filter_map(|it| usize::try_from(it).ok()));
        if is_long {
            lengths.extend(LONG_LENGTHS);
        }
        lengths.sort_unstable();
        lengths.dedup();
        lengths
    }
}

/// The values for a parameter.
#[derive(Clone)]
pub(in crate::contracts) struct Values {
    pub(in crate::contracts) values: Vec<Value>,
    /// Whether the type has no other value.
    pub(in crate::contracts) are_all: bool,
}

/// The values of the type `ty`, with long lists and texts, `-0.0` and NaN when `is_long` is
/// true. `None`
/// when a part has a type whose values a program can only make with a function.
pub(in crate::contracts) fn values_of<'p>(
    program: &TypedProgram<'p>,
    types: &KnownTypes<'p>,
    ty: &Type,
    known: &Known,
    is_long: bool,
) -> Option<Values> {
    let values = values_in(program, types, ty, known, is_long, MAX_DEPTH)?;
    (!values.values.is_empty()).then_some(values)
}

fn values_in<'p>(
    program: &TypedProgram<'p>,
    types: &KnownTypes<'p>,
    ty: &Type,
    known: &Known,
    is_long: bool,
    depth: usize,
) -> Option<Values> {
    let some = |values: Vec<Value>| Values {
        values,
        are_all: false,
    };
    let part = |ty: &Type| match depth {
        0 => None,
        _ => values_in(program, types, ty, known, is_long, depth - 1),
    };
    let mut values = match ty {
        Type::Int(kind) => {
            let limits = IntRange::of_kind(*kind);
            let ends = [limits.lower, limits.upper].into_iter().flatten();
            let numbers = known.numbers.iter().copied();
            let numbers = numbers.filter(|it| IntRange::exactly(*it).is_within(limits));
            let mut numbers = numbers.take(MAX_VALUES - 2).collect::<Vec<_>>();
            for end in ends {
                if !numbers.contains(&end) {
                    numbers.push(end);
                }
            }
            let value = |value: i128| ExactInt::new(value < 0, value.unsigned_abs());
            let numbers = numbers.into_iter().map(|number| Value::Int {
                value: value(number),
                kind: *kind,
            });
            some(numbers.collect())
        }
        Type::Bool => Values {
            values: vec![Value::Bool(false), Value::Bool(true)],
            are_all: true,
        },
        Type::Unit => Values {
            values: vec![Value::Unit],
            are_all: true,
        },
        Type::Data(name) => match &*types.data(program, name) {
            Data::Struct { fields, .. } => {
                let parts = fields.iter().map(|(_, ty)| part(ty));
                let parts = parts.collect::<Option<Vec<_>>>()?;
                let count = parts
                    .iter()
                    .fold(1usize, |all, it| all.saturating_mul(it.values.len()));
                let are_all = count <= MAX_VALUES && parts.iter().all(|it| it.are_all);
                let parts = parts.into_iter().map(|it| it.values).collect::<Vec<_>>();
                let names = || fields.iter().map(|(name, _)| name.clone());
                let values = choices(&parts, MAX_VALUES).into_iter();
                let values = values.map(|values| Value::Struct {
                    ty: name.clone(),
                    fields: names().zip(values).collect(),
                });
                Values {
                    values: values.collect(),
                    are_all,
                }
            }
            Data::Enum(variants) => enum_values(name, variants, part)?,
        },
        Type::Never => return None,
        Type::Other(name) => {
            if let Some(width) = Float::width_of(name) {
                let special: &[f64] = if is_long { &[-0.0, f64::NAN] } else { &[] };
                let floats = known.floats.iter().chain(special);
                let floats = floats.map(|it| Value::Float(Float::new(*it, width)));
                some(floats.collect())
            } else if &**name == "Char" {
                some(known.chars.iter().copied().map(Value::Char).collect())
            } else if &**name == "String" {
                some(texts(known, is_long))
            } else if base_of(name) == "Vec" {
                let element = type_args(name).into_iter().next()?;
                let element = part(&program.type_named(&element, &TypeArgs::new()))?;
                let lists = lists(element.values, known, is_long);
                some(items_of(name, lists))
            } else {
                return None;
            }
        }
    };
    if values.values.len() > MAX_VALUES {
        values.are_all = false;
        // The last ones are the ends of a type and the long lists.
        let end = values.values.split_off(values.values.len() - 6);
        values.values.truncate(MAX_VALUES - 6);
        values.values.extend(end);
    }
    Some(values)
}

/// The values of the enum `name`. A variant that has itself inside gets no value at the
/// deepest place.
fn enum_values(
    name: &super::program::DataName,
    variants: &[(&str, Option<Type>)],
    part: impl Fn(&Type) -> Option<Values>,
) -> Option<Values> {
    let mut are_all = true;
    let mut of_variants = Vec::new();
    for (index, (variant, ty)) in variants.iter().enumerate() {
        let payloads = match ty {
            Some(ty) => match part(ty) {
                Some(payloads) => {
                    are_all &= payloads.are_all;
                    let payloads = payloads.values.into_iter();
                    payloads.map(|it| Some(Box::new(it))).collect()
                }
                None => {
                    are_all = false;
                    Vec::new()
                }
            },
            None => vec![None],
        };
        let value = |payload| Value::Enum {
            ty: name.clone(),
            name: variant.to_string(),
            variant: index,
            payload,
        };
        of_variants.push(payloads.into_iter().map(value).collect::<Vec<_>>());
    }
    // One value of each variant, then the second one of each.
    let mut values = Vec::new();
    let most = of_variants.iter().map(Vec::len).max()?;
    for place in 0..most {
        values.extend(of_variants.iter().filter_map(|it| it.get(place)).cloned());
    }
    Some(Values { values, are_all })
}

fn texts(known: &Known, is_long: bool) -> Vec<Value> {
    let mut texts = known.texts.clone();
    if is_long {
        let all = known.texts.concat();
        texts.extend([all.repeat(3), all]);
    }
    let lengths = known.lengths(is_long).into_iter();
    texts.extend(lengths.map(|length| "a".repeat(length)));
    texts.sort_by_key(|text| text.chars().count());
    let mut seen = BTreeSet::new();
    texts.retain(|text| seen.insert(text.clone()));
    texts.into_iter().map(Value::Text).collect()
}

/// Lists of `elements`, the short ones first.
fn lists(elements: Vec<Value>, known: &Known, is_long: bool) -> Vec<Vec<Value>> {
    let mut elements = elements;
    // An element that is not 0 is easier to see: `[1]` and not `[0]`.
    let is_one = |value: &Value| matches!(value, Value::Int { value, .. } if *value == ExactInt::from(1u128));
    if let Some(place) = elements.iter().position(is_one) {
        elements[..=place].rotate_right(1);
    }
    let mut lists = vec![Vec::new()];
    let Some(first) = elements.first().cloned() else {
        return lists;
    };
    lists.extend(elements.iter().take(6).map(|it| vec![it.clone()]));
    let nth = |place: usize| elements.get(place).unwrap_or(&first).clone();
    if elements.len() > 1 {
        lists.push(vec![nth(0), nth(1)]);
        lists.push(vec![nth(1), nth(0)]);
        lists.push(vec![nth(0), nth(2), nth(1)]);
        lists.push(vec![nth(2), nth(1), nth(0)]);
    }
    lists.push(vec![first.clone(); 2]);
    lists.push(vec![first.clone(); 3]);
    for length in known.lengths(is_long).into_iter().filter(|it| *it > 3) {
        lists.push(elements.iter().cycle().take(length).cloned().collect());
    }
    lists.sort_by_key(Vec::len);
    lists
}
