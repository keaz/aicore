//! The clauses that the self-contained tests of a spec can have, and a body for the function
//! that fulfills them.
//!
//! The tests have the function and its types, but nothing else of the project. So a part of a
//! clause stays only when [`Facts`] can evaluate it with the values of the first test, and
//! when it is true there.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use super::{
    boundary_cases, default_value_for_type, literal_value, next_char, overrides_for_root,
    positive_overrides, render_char, render_expr, render_string_literal, render_type_expr,
    trim_float, visit_expr, Binding, OverrideMap, ParsedSpec, TypeIndex,
};
use crate::ast::{self, BinOp, Expr, ExprKind, Item, TypeKind, UnaryOp};
use crate::const_eval::IntKind;
use crate::lexer;
use crate::parser;

/// A value that a clause works with.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Known {
    Int(i128),
    Float(f64),
    Bool(bool),
    Char(char),
    Text(String),
    Unit,
    /// A tuple, a struct or a variant, with the parts by name or by number.
    Made(String, BTreeMap<String, Known>),
}

impl Known {
    pub(super) fn is_negative(&self) -> bool {
        match self {
            Known::Int(value) => *value < 0,
            Known::Float(value) => *value < 0.0,
            _ => false,
        }
    }

    /// The value and those next to it.
    pub(super) fn with_neighbors(&self) -> Vec<Known> {
        let mut values = vec![self.clone()];
        values.extend(match self {
            Known::Int(value) => vec![Known::Int(value + 1), Known::Int(value - 1)],
            Known::Float(value) => vec![Known::Float(value + 1.0), Known::Float(value - 1.0)],
            Known::Bool(value) => vec![Known::Bool(!value)],
            Known::Char(value) => vec![Known::Char(next_char(*value))],
            Known::Text(value) => vec![Known::Text(format!("{value}_alt"))],
            Known::Unit | Known::Made(..) => Vec::new(),
        });
        values
    }

    /// The numbers that this one becomes when it moves by the way between `lhs` and `rhs`.
    pub(super) fn on_the_way(&self, lhs: &Known, rhs: &Known) -> Vec<Known> {
        match (self, lhs, rhs) {
            (Known::Int(value), Known::Int(lhs), Known::Int(rhs)) => {
                let way = rhs - lhs;
                vec![Known::Int(value + way), Known::Int(value - way)]
            }
            (Known::Float(value), Known::Float(lhs), Known::Float(rhs)) => {
                let way = rhs - lhs;
                let values = [value + way, value - way].into_iter();
                let values = values.filter(|it| it.is_finite());
                values.map(Known::Float).collect()
            }
            _ => Vec::new(),
        }
    }
}

/// The value as a program writes it. `None` for a value with parts.
pub(super) fn text(value: &Known) -> Option<String> {
    Some(match value {
        Known::Int(value) => value.to_string(),
        Known::Float(value) => trim_float(*value),
        Known::Bool(value) => value.to_string(),
        Known::Char(value) => render_char(*value),
        Known::Text(value) => render_string_literal(value),
        Known::Unit | Known::Made(..) => return None,
    })
}

/// What a file with only the function and its types knows.
#[derive(Default, Clone)]
pub(super) struct Facts {
    values: BTreeMap<String, Known>,
    /// The structs and variants that the file declares, and the ones of the language.
    constructors: BTreeSet<String>,
    structs: BTreeSet<String>,
    /// The refinement types, which compare as their one value.
    refined: BTreeSet<String>,
}

impl Facts {
    /// The facts for the types `declared` of the project, and for the first values of the
    /// parameters.
    pub(super) fn new(
        declared: &[String],
        type_index: &TypeIndex,
        bindings: &[Binding],
    ) -> anyhow::Result<Self> {
        let mut facts = Self::default();
        let of_language = ["None", "Some", "Ok", "Err", "Tuple"];
        facts.constructors.extend(of_language.map(str::to_string));
        for name in declared {
            if let Some(strukt) = type_index.struct_shape(name)? {
                facts.constructors.insert(name.clone());
                facts.structs.insert(name.clone());
                if strukt.form == ast::StructShape::Refined {
                    facts.refined.insert(name.clone());
                }
            }
            if let Some(shape) = type_index.enum_shape(name)? {
                let variants = shape.variants.iter().map(|it| it.name.clone());
                facts.constructors.extend(variants);
            }
        }
        for binding in bindings {
            facts.set(&binding.name, &binding.value);
        }
        Ok(facts)
    }

    /// Gives `name` the value that the program text `value` has, if that is known.
    pub(super) fn set(&mut self, name: &str, value: &str) {
        match parse_expression(value).and_then(|value| self.value_of(&value)) {
            Some(value) => self.values.insert(name.to_string(), value),
            None => self.values.remove(name),
        };
    }

    /// Whether `condition` is true. `None` when it has a name or a form that is not known.
    pub(super) fn holds(&self, condition: &Expr) -> Option<bool> {
        match self.value_of(condition)? {
            Known::Bool(value) => Some(value),
            _ => None,
        }
    }

    /// The value at `path`, such as `user.age`. A refinement type counts as its one value.
    pub(super) fn part(&self, path: &[String]) -> Option<&Known> {
        let (root, fields) = path.split_first()?;
        let mut value = self.values.get(root)?;
        for field in fields {
            let Known::Made(_, parts) = value else {
                return None;
            };
            value = parts.get(field)?;
        }
        while let Known::Made(name, parts) = value {
            match parts.get("0") {
                Some(inside) if self.refined.contains(name) => value = inside,
                _ => break,
            }
        }
        Some(value)
    }

    /// Gives the part at `path` the value `new`.
    pub(super) fn set_part(&mut self, path: &[String], new: Known) {
        let Some((root, fields)) = path.split_first() else {
            return;
        };
        let Some(mut value) = self.values.get_mut(root) else {
            return;
        };
        for field in fields {
            let Known::Made(_, parts) = value else {
                return;
            };
            let Some(part) = parts.get_mut(field) else {
                return;
            };
            value = part;
        }
        while matches!(value, Known::Made(name, _) if self.refined.contains(name)) {
            let Known::Made(_, parts) = value else {
                return;
            };
            let Some(part) = parts.get_mut("0") else {
                return;
            };
            value = part;
        }
        *value = new;
    }

    /// Adds the paths of the values without parts in the struct or tuple at `path`.
    pub(super) fn leaves(&self, path: Vec<String>, places: &mut Vec<Vec<String>>) {
        match self.part(&path) {
            Some(Known::Made(name, parts)) => {
                // A variant of an enum has no path to its value.
                if name != "Tuple" && !self.structs.contains(name) {
                    return;
                }
                for field in parts.keys() {
                    let mut path = path.clone();
                    path.push(field.clone());
                    self.leaves(path, places);
                }
            }
            Some(Known::Unit) | None => {}
            Some(_) if places.contains(&path) => {}
            Some(_) => places.push(path),
        }
    }

    /// How many invariants of their types the values break.
    pub(super) fn broken_invariants(&self, type_index: &TypeIndex) -> usize {
        let values = self.values.values();
        values.map(|it| self.broken_in(it, type_index)).sum()
    }

    fn broken_in(&self, value: &Known, type_index: &TypeIndex) -> usize {
        let Known::Made(name, parts) = value else {
            return 0;
        };
        let inside = parts.values();
        let inside: usize = inside.map(|it| self.broken_in(it, type_index)).sum();
        let Some(strukt) = type_index.struct_shape(name).ok().flatten() else {
            return inside;
        };
        let Some(invariant) = &strukt.invariant else {
            return inside;
        };
        let mut facts = self.clone();
        facts.values = parts.clone();
        // `self` is the value inside of a newtype and of a refinement type.
        let own = parts.get("0").filter(|_| strukt.form.is_one_value());
        let own = own.unwrap_or(value).clone();
        facts.values.insert("self".to_string(), own);
        inside + usize::from(facts.holds(invariant) == Some(false))
    }

    /// Whether the two numbers in `comparison` are as near to each other as it allows.
    /// `None` when it does not compare two known numbers.
    pub(super) fn is_at_edge(&self, comparison: &Expr) -> Option<bool> {
        let ExprKind::Binary { op, lhs, rhs } = &comparison.kind else {
            return None;
        };
        let wanted = match op {
            BinOp::Eq | BinOp::Le | BinOp::Ge => 0,
            BinOp::Ne | BinOp::Lt | BinOp::Gt => 1,
            _ => return None,
        };
        let (lhs, rhs) = (self.value_of(lhs)?, self.value_of(rhs)?);
        match (self.plain(lhs), self.plain(rhs)) {
            (Known::Int(lhs), Known::Int(rhs)) => Some((lhs - rhs).abs() == wanted),
            (Known::Float(lhs), Known::Float(rhs)) => Some((lhs - rhs).abs() == wanted as f64),
            _ => None,
        }
    }

    pub(super) fn value_of(&self, expr: &Expr) -> Option<Known> {
        if let Some(value) = ast::old_value(expr) {
            return self.value_of(value);
        }
        Some(match &expr.kind {
            ExprKind::Int(value, _) => Known::Int(i128::try_from(*value).ok()?),
            ExprKind::Float(value, _) => Known::Float(*value),
            ExprKind::Bool(value) => Known::Bool(*value),
            ExprKind::Char(value) => Known::Char(*value),
            ExprKind::String(value) => Known::Text(value.clone()),
            ExprKind::Unit => Known::Unit,
            ExprKind::Var(name) => match self.values.get(name) {
                Some(value) => value.clone(),
                None => self.made(name, BTreeMap::new())?,
            },
            ExprKind::Call {
                callee,
                args,
                arg_names,
                type_args,
                is_path: false,
            } if type_args.is_empty() && arg_names.iter().all(Option::is_none) => {
                let ExprKind::Var(name) = &callee.kind else {
                    return None;
                };
                let parts = args.iter().enumerate();
                let parts =
                    parts.map(|(index, arg)| Some((index.to_string(), self.value_of(arg)?)));
                self.made(name, parts.collect::<Option<_>>()?)?
            }
            ExprKind::StructInit { name, fields } => {
                let parts = fields
                    .iter()
                    .map(|(field, value, _)| Some((field.clone(), self.value_of(value)?)));
                self.made(name, parts.collect::<Option<_>>()?)?
            }
            ExprKind::FieldAccess { base, field } => match self.value_of(base)? {
                Known::Made(_, parts) => parts.get(field)?.clone(),
                _ => return None,
            },
            ExprKind::Unary { op, expr } => match (op, self.value_of(expr)?) {
                (UnaryOp::Not, Known::Bool(value)) => Known::Bool(!value),
                (UnaryOp::Neg, Known::Int(value)) => Known::Int(-value),
                (UnaryOp::Neg, Known::Float(value)) => Known::Float(-value),
                _ => return None,
            },
            // Both sides have to be known, because the file has both.
            ExprKind::Binary { op, lhs, rhs } => {
                self.combine(*op, self.value_of(lhs)?, self.value_of(rhs)?)?
            }
            _ => return None,
        })
    }

    fn made(&self, name: &str, parts: BTreeMap<String, Known>) -> Option<Known> {
        let is_known = self.constructors.contains(name);
        is_known.then(|| Known::Made(name.to_string(), parts))
    }

    /// The one value of a refinement type.
    pub(super) fn plain(&self, value: Known) -> Known {
        match value {
            Known::Made(name, mut parts) if self.refined.contains(&name) => match parts.remove("0")
            {
                Some(value) => self.plain(value),
                None => Known::Made(name, parts),
            },
            other => other,
        }
    }

    fn combine(&self, op: BinOp, lhs: Known, rhs: Known) -> Option<Known> {
        let (lhs, rhs) = (self.plain(lhs), self.plain(rhs));
        if op.is_comparison() {
            return compare(op, &lhs, &rhs).map(Known::Bool);
        }
        Some(match (lhs, rhs) {
            (Known::Bool(lhs), Known::Bool(rhs)) => Known::Bool(match op {
                BinOp::And => lhs && rhs,
                BinOp::Or => lhs || rhs,
                _ => return None,
            }),
            (Known::Int(lhs), Known::Int(rhs)) => {
                let value = match op {
                    BinOp::Add => lhs.checked_add(rhs)?,
                    BinOp::Sub => lhs.checked_sub(rhs)?,
                    BinOp::Mul => lhs.checked_mul(rhs)?,
                    BinOp::Div => lhs.checked_div(rhs)?,
                    BinOp::Mod => lhs.checked_rem(rhs)?,
                    _ => return None,
                };
                Known::Int(i64::try_from(value).ok()?.into())
            }
            (Known::Float(lhs), Known::Float(rhs)) => Known::Float(match op {
                BinOp::Add => lhs + rhs,
                BinOp::Sub => lhs - rhs,
                BinOp::Mul => lhs * rhs,
                BinOp::Div => lhs / rhs,
                _ => return None,
            }),
            _ => return None,
        })
    }
}

fn compare(op: BinOp, lhs: &Known, rhs: &Known) -> Option<bool> {
    let order = match (lhs, rhs) {
        (Known::Int(lhs), Known::Int(rhs)) => Some(lhs.cmp(rhs)),
        (Known::Float(lhs), Known::Float(rhs)) => Some(lhs.partial_cmp(rhs)?),
        (Known::Char(lhs), Known::Char(rhs)) => Some(lhs.cmp(rhs)),
        (Known::Bool(_), Known::Bool(_))
        | (Known::Text(_), Known::Text(_))
        | (Known::Unit, Known::Unit)
        | (Known::Made(..), Known::Made(..)) => None,
        _ => return None,
    };
    let is_equal = order.map_or(lhs == rhs, Ordering::is_eq);
    Some(match op {
        BinOp::Eq => is_equal,
        BinOp::Ne => !is_equal,
        BinOp::Lt => order?.is_lt(),
        BinOp::Le => order?.is_le(),
        BinOp::Gt => order?.is_gt(),
        BinOp::Ge => order?.is_ge(),
        _ => return None,
    })
}

/// Whether `lhs op rhs` is true for two literals of a program.
pub(super) fn literals_hold(op: BinOp, lhs: &str, rhs: &str) -> bool {
    let facts = Facts::default();
    let value = |text| parse_expression(text).and_then(|it| facts.value_of(&it));
    match (value(lhs), value(rhs)) {
        (Some(lhs), Some(rhs)) => compare(op, &lhs, &rhs) == Some(true),
        _ => false,
    }
}

fn parse_expression(text: &str) -> Option<Expr> {
    let source = format!("fn value() -> () {{\n{text}\n}}\n");
    let (program, diagnostics) = parser::parse(&source, "<synthesize-value>");
    if diagnostics.iter().any(|it| it.is_error()) {
        return None;
    }
    match program?.items.pop()? {
        Item::Function(function) => function.body.tail.map(|it| *it),
        _ => None,
    }
}

/// The parts of `a && b && c`.
pub(super) fn conjuncts(clause: &Expr) -> Vec<&Expr> {
    match &clause.kind {
        ExprKind::Binary {
            op: BinOp::And,
            lhs,
            rhs,
        } => {
            let mut parts = conjuncts(lhs);
            parts.extend(conjuncts(rhs));
            parts
        }
        _ => vec![clause],
    }
}

/// The part of a clause that the tests have.
#[derive(Default)]
pub(super) struct KeptClause {
    pub(super) clause: Option<Expr>,
    pub(super) text: Option<String>,
    /// The other parts, and whether a value breaks them.
    pub(super) left_out: Vec<(String, bool)>,
}

/// The parts of `clause`, with the text `raw`, that are true.
pub(super) fn keep(clause: Option<&Expr>, raw: Option<&String>, facts: &Facts) -> KeptClause {
    let mut kept = KeptClause::default();
    let (Some(clause), Some(raw)) = (clause, raw) else {
        return kept;
    };
    let mut texts = Vec::new();
    let parts = conjuncts(clause);
    let is_one = parts.len() == 1;
    for part in parts {
        let text = match (is_one, render_expr(part)) {
            (true, _) => Some(raw.clone()),
            (false, text) => text.ok(),
        };
        let holds = facts.holds(part);
        let (Some(text), Some(true)) = (&text, holds) else {
            let text = text.unwrap_or_else(|| raw.clone());
            kept.left_out.push((text, holds == Some(false)));
            continue;
        };
        texts.push(match part.kind {
            ExprKind::Binary { op: BinOp::Or, .. } => format!("({text})"),
            _ => text.clone(),
        });
        kept.clause = Some(match kept.clause.take() {
            None => part.clone(),
            Some(before) => Expr {
                span: clause.span,
                kind: ExprKind::Binary {
                    op: BinOp::And,
                    lhs: Box::new(before),
                    rhs: Box::new(part.clone()),
                },
            },
        });
    }
    kept.text = match (kept.left_out.is_empty(), texts.is_empty()) {
        (true, _) => Some(raw.clone()),
        (false, false) => Some(texts.join(" && ")),
        (false, true) => None,
    };
    kept
}

/// `clause` for the place after the call: each `old(e)` is a name there. The lines give the
/// names their values before the call.
pub(super) fn after_call(clause: &str, params: &[ast::Param]) -> (Vec<String>, String) {
    let (tokens, _) = lexer::lex(clause, "");
    let text = |index: usize| {
        let span = tokens.get(index).map(|it| it.span)?;
        clause.get(span.start..span.end)
    };
    let is_free = |name: &String| params.iter().all(|param| param.name != *name);
    let mut names = (1..).map(|number| format!("old_{number}")).filter(is_free);
    let mut lines = Vec::new();
    let mut after = String::new();
    let (mut copied, mut index) = (0, 0);
    while index < tokens.len() {
        let is_method = index > 0 && text(index - 1) == Some(".");
        if is_method || text(index) != Some("old") || text(index + 1) != Some("(") {
            index += 1;
            continue;
        }
        let mut depth = 0usize;
        let end = (index + 1..tokens.len()).find(|it| {
            match text(*it) {
                Some("(") => depth += 1,
                Some(")") => depth -= 1,
                _ => {}
            }
            depth == 0
        });
        let (Some(end), Some(name)) = (end, names.next()) else {
            break;
        };
        let value = &clause[tokens[index + 1].span.end..tokens[end].span.start];
        lines.push(format!("    let {name} = {value};"));
        after.push_str(&clause[copied..tokens[index].span.start]);
        after.push_str(&name);
        copied = tokens[end].span.end;
        index = end + 1;
    }
    after.push_str(&clause[copied..]);
    (lines, after)
}

/// Bodies for the function, the best one first when they are equally good.
pub(super) struct Bodies(Vec<Body>);

struct Body {
    text: String,
    /// The clause says `result == text`.
    is_exact: bool,
}

impl Bodies {
    pub(super) fn of(spec: &ParsedSpec, type_index: &TypeIndex) -> anyhow::Result<Self> {
        let ret_type = &spec.function.ret_type;
        let default =
            |overrides: &OverrideMap| default_value_for_type(ret_type, type_index, overrides);
        let mut exact = Vec::new();
        let mut near = Vec::new();
        if let Some(ensures) = &spec.function.ensures {
            for part in conjuncts(ensures) {
                let Some((op, bound)) = bound_of_result(part) else {
                    continue;
                };
                if !can_be_result(bound, spec, type_index) {
                    continue;
                }
                let Ok(text) = render_expr(bound) else {
                    continue;
                };
                let is_literal = literal_value(bound).is_some();
                let is_integer = matches!(&ret_type.kind, TypeKind::Named { name, .. }
                    if IntKind::from_type_name(name).is_some());
                match op {
                    BinOp::Eq => exact.push(text),
                    _ if is_literal => {}
                    BinOp::Ge | BinOp::Le => near.push(text),
                    BinOp::Gt if is_integer => near.push(format!("({text}) + 1")),
                    BinOp::Lt if is_integer => near.push(format!("({text}) - 1")),
                    _ => {}
                }
            }
            // A bound such as `x` is right for each `x`, and a value perhaps only for the first.
            let cases = boundary_cases(&spec.function, ensures, type_index);
            let cases = positive_overrides(&cases);
            near.push(default(&overrides_for_root(&cases, "result"))?);
        }
        near.push(default(&OverrideMap::new())?);
        let bodies = |texts: Vec<String>, is_exact| {
            let bodies = texts.into_iter();
            bodies.map(move |text| Body { text, is_exact })
        };
        Ok(Self(
            bodies(exact, true).chain(bodies(near, false)).collect(),
        ))
    }

    /// The body that fulfills the most of `ensures`. With `is_alone`, the file has only the
    /// function and its types, so each name in the body has to be known.
    pub(super) fn best(&self, ensures: Option<&Expr>, facts: &mut Facts, is_alone: bool) -> String {
        let parts = ensures.map(conjuncts).unwrap_or_default();
        let mut best = None;
        for body in &self.0 {
            facts.set("result", &body.text);
            if is_alone && body.is_exact && !facts.values.contains_key("result") {
                continue;
            }
            let results: Vec<_> = parts.iter().map(|part| facts.holds(part)).collect();
            let count = |of| results.iter().filter(|it| **it == Some(of)).count();
            let rank = (count(false) == 0, body.is_exact, count(true));
            if best.as_ref().is_none_or(|(before, _)| rank > *before) {
                best = Some((rank, &body.text));
            }
        }
        let text = best.map(|(_, text)| text.clone()).unwrap_or_default();
        facts.set("result", &text);
        text
    }
}

/// `op` and `x` of `result op x`, also for `x op result` and `old(x)`.
fn bound_of_result(part: &Expr) -> Option<(BinOp, &Expr)> {
    let ExprKind::Binary { op, lhs, rhs } = &part.kind else {
        return None;
    };
    let is_result = |it: &Expr| matches!(&it.kind, ExprKind::Var(name) if name == "result");
    let (op, bound) = match (is_result(lhs), is_result(rhs)) {
        (true, false) => (*op, rhs.as_ref()),
        (false, true) => (super::flip_operator(*op), lhs.as_ref()),
        _ => return None,
    };
    Some((op, ast::old_value(bound).unwrap_or(bound)))
}

fn is_name(expr: &Expr, name: &str) -> bool {
    matches!(&expr.kind, ExprKind::Var(it) if it == name)
}

/// Whether the function can return `bound`.
fn can_be_result(bound: &Expr, spec: &ParsedSpec, type_index: &TypeIndex) -> bool {
    let mut has_result = false;
    visit_expr(bound, &mut |it| {
        has_result |= is_name(it, "result") || ast::old_value(it).is_some();
    });
    if has_result {
        return false;
    }
    let ret_type = &spec.function.ret_type;
    let is_of_project =
        matches!(&ret_type.kind, TypeKind::Named { name, .. } if type_index.declares(name));
    match &bound.kind {
        // `result == 5` of a refinement type returns `Port(5)`: see `Bodies::of`.
        _ if is_of_project && literal_value(bound).is_some() => false,
        ExprKind::Var(name) if is_of_project => {
            let param = spec.function.params.iter().find(|it| &it.name == name);
            param.is_none_or(|it| render_type_expr(&it.ty) == render_type_expr(ret_type))
        }
        _ => true,
    }
}
