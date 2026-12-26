//! Pattern-match exhaustiveness and reachability.
//!
//! Implements the usefulness algorithm from Luc Maranget, "Warnings for
//! pattern matching" (JFP 2007). Patterns are deconstructed into
//! constructors applied to sub-patterns, so nested payloads, tuples, structs,
//! literals, wildcards and or-patterns are all handled uniformly:
//!
//! - an arm is unreachable when its pattern is not useful with respect to the
//!   (unguarded) arms above it;
//! - a match is exhaustive when a wildcard is not useful with respect to all
//!   unguarded arms; otherwise the algorithm produces witness patterns of
//!   values that no arm matches.
//!
//! Types are described by a [`PatternTypes`] oracle so the algorithm itself
//! is independent of the checker. Integer and `Char` values are value
//! ranges ([`Ctor::Range`]) over the type's domain: a column of ranges is
//! split at every range boundary, so `0..=127 | 128..=255` covers `UInt8`
//! and a missing value is reported as the uncovered range. Types with
//! infinitely many values and no domain (`String`, floats, generic
//! parameters, unknown types) have no complete constructor set; only a
//! wildcard or binding covers them.

use std::collections::{BTreeSet, HashSet};

/// A pattern constructor.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ctor {
    /// Enum, `Option` or `Result` variant.
    Variant(String),
    Bool(bool),
    Unit,
    /// Tuple of the given arity.
    Tuple(usize),
    /// Struct with the given name; fields follow [`PatternTypes::field_types`].
    Struct(String),
    /// String or float literal, rendered as written in source.
    Literal(String),
    /// Inclusive range of integer or char values, in the order-preserving
    /// encoding of [`PatternTypes::int_domain`]; a literal is `Range(v, v)`.
    Range(i128, i128),
}

/// A deconstructed pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pat {
    Wild,
    Ctor(Ctor, Vec<Pat>),
    Or(Vec<Pat>),
}

/// Type information needed by the algorithm.
pub trait PatternTypes {
    /// Every constructor of `ty` when the type has finitely many, `None`
    /// otherwise (integers, strings, chars, generic and unknown types).
    fn constructors(&self, ty: &str) -> Option<Vec<Ctor>>;

    /// Types of the sub-patterns of `ctor` for a value of type `ty`.
    fn field_types(&self, ty: &str, ctor: &Ctor) -> Vec<String>;

    /// Field names of a struct constructor, in the order of `field_types`.
    fn struct_field_names(&self, ty: &str) -> Vec<String>;

    /// For integer and `Char` types: the encoded values of the type as
    /// disjoint inclusive ranges in ascending order (one range for an
    /// integer type; two for `Char`, around the surrogates).
    fn int_domain(&self, _ty: &str) -> Option<Vec<(i128, i128)>> {
        None
    }

    /// Whether a pattern for the only field of the struct type `ty` is also a pattern for
    /// `ty` itself: `80` for a `Port`, which is a refinement type.
    fn reads_as_its_field(&self, _ty: &str) -> bool {
        false
    }

    /// Source form of the encoded value `value` of `ty` (`-3`, `'a'`).
    fn render_int(&self, _ty: &str, value: i128) -> String {
        value.to_string()
    }
}

/// Maximum number of witnesses reported for one match.
pub const MAX_WITNESSES: usize = 8;

/// The patterns of the arms of a `match` without a guard.
#[derive(Debug, Default)]
pub struct Arms {
    rows: Vec<Vec<Pat>>,
    /// Those that are nothing but a constructor (see [`plain_constructor`]).
    plain: HashSet<Ctor>,
    has_other: bool,
}

impl Arms {
    pub fn push(&mut self, pat: Pat) {
        match plain_constructor(&pat) {
            Some(ctor) => {
                self.plain.insert(ctor.clone());
            }
            None => self.has_other = true,
        }
        self.rows.push(vec![pat]);
    }

    /// Whether `pat` matches some value that no arm matches.
    pub fn is_useful(&self, pat: &Pat, column: &[String], types: &dyn PatternTypes) -> bool {
        // Two different plain constructors have no value in common. This is the usual
        // `match` with a value or a variant in each arm, which can have thousands of them.
        if let Some(ctor) = plain_constructor(pat).filter(|_| !self.has_other) {
            return !self.plain.contains(ctor);
        }
        is_useful(&self.rows, std::slice::from_ref(pat), column, types)
    }

    /// Patterns for values that no arm matches, at most [`MAX_WITNESSES`].
    pub fn missing(&self, column: &[String], types: &dyn PatternTypes) -> Vec<Vec<Pat>> {
        if self.rows.iter().any(|row| row[0] == Pat::Wild) {
            return Vec::new();
        }
        missing_rows(&self.rows, column, types, MAX_WITNESSES)
    }
}

/// The constructor of a pattern that matches each value of it, and no other: `3`, `"a"`,
/// `Red`, `Some(_)`. Not a range, which can have values in common with another one.
fn plain_constructor(pat: &Pat) -> Option<&Ctor> {
    let Pat::Ctor(ctor, args) = pat else {
        return None;
    };
    let is_range = matches!(ctor, Ctor::Range(lo, hi) if lo != hi);
    let is_plain = !is_range && args.iter().all(|arg| *arg == Pat::Wild);
    is_plain.then_some(ctor)
}

/// Whether `row` matches some value that no row of `matrix` matches.
pub fn is_useful(
    matrix: &[Vec<Pat>],
    row: &[Pat],
    tys: &[String],
    types: &dyn PatternTypes,
) -> bool {
    let Some((head, rest)) = row.split_first() else {
        return matrix.is_empty();
    };
    let ty = &tys[0];
    match head {
        Pat::Ctor(Ctor::Range(lo, hi), _) => {
            // Useful when some piece of the range, split at the column's
            // boundaries, is.
            let boundaries = range_boundaries(matrix);
            split_range(*lo, *hi, &boundaries)
                .into_iter()
                .any(|(a, b)| {
                    let specialized = specialize(matrix, &Ctor::Range(a, b), 0);
                    is_useful(&specialized, rest, &tys[1..], types)
                })
        }
        Pat::Ctor(ctor, args) => {
            let fields = types.field_types(ty, ctor);
            let specialized = specialize(matrix, ctor, fields.len());
            let mut next_row = pad(args, fields.len());
            next_row.extend(rest.iter().cloned());
            let next_tys = concat(&fields, &tys[1..]);
            is_useful(&specialized, &next_row, &next_tys, types)
        }
        Pat::Or(alternatives) => alternatives.iter().any(|alternative| {
            let mut next_row = vec![alternative.clone()];
            next_row.extend(rest.iter().cloned());
            is_useful(matrix, &next_row, tys, types)
        }),
        Pat::Wild => {
            if let Some(pieces) = domain_pieces(matrix, ty, types) {
                return pieces.into_iter().any(|(a, b)| {
                    let specialized = specialize(matrix, &Ctor::Range(a, b), 0);
                    is_useful(&specialized, rest, &tys[1..], types)
                });
            }
            let seen = head_constructors(matrix);
            match complete_signature(ty, &seen, types) {
                Some(all) => all.iter().any(|ctor| {
                    let fields = types.field_types(ty, ctor);
                    let specialized = specialize(matrix, ctor, fields.len());
                    let mut next_row = vec![Pat::Wild; fields.len()];
                    next_row.extend(rest.iter().cloned());
                    let next_tys = concat(&fields, &tys[1..]);
                    is_useful(&specialized, &next_row, &next_tys, types)
                }),
                None => is_useful(&default_matrix(matrix), rest, &tys[1..], types),
            }
        }
    }
}

/// Rows of patterns (one per column type in `tys`) that no row of `matrix`
/// matches. Empty when the matrix is exhaustive. At most `limit` rows.
pub fn missing_rows(
    matrix: &[Vec<Pat>],
    tys: &[String],
    types: &dyn PatternTypes,
    limit: usize,
) -> Vec<Vec<Pat>> {
    if limit == 0 {
        return Vec::new();
    }
    let Some(ty) = tys.first() else {
        return if matrix.is_empty() {
            vec![Vec::new()]
        } else {
            Vec::new()
        };
    };
    // For a finite type that the column mentions, split on every
    // constructor: unmentioned constructors specialize to the wildcard rows,
    // so this enumerates every uncovered combination. Otherwise (an infinite
    // type, or a column of wildcards only) any head value works: `_`.
    if let Some(pieces) = domain_pieces(matrix, ty, types) {
        let mut out: Vec<Vec<Pat>> = Vec::new();
        for (a, b) in pieces {
            let specialized = specialize(matrix, &Ctor::Range(a, b), 0);
            for rest in missing_rows(&specialized, &tys[1..], types, limit) {
                // Adjacent uncovered pieces with the same remaining columns
                // are reported as one range.
                if let Some(last) = out.last_mut() {
                    let same_rest = last[1..] == rest[..];
                    if let (Some(Pat::Ctor(Ctor::Range(_, prev_hi), _)), true) =
                        (last.first_mut(), same_rest)
                    {
                        if prev_hi.checked_add(1) == Some(a) {
                            *prev_hi = b;
                            continue;
                        }
                    }
                }
                if out.len() >= limit {
                    return out;
                }
                let mut witness = vec![Pat::Ctor(Ctor::Range(a, b), Vec::new())];
                witness.extend(rest);
                out.push(witness);
            }
        }
        return out;
    }
    let seen = head_constructors(matrix);
    if let Some(all) = types.constructors(ty).filter(|_| !seen.is_empty()) {
        let mut out = Vec::new();
        for ctor in all {
            let fields = types.field_types(ty, &ctor);
            let specialized = specialize(matrix, &ctor, fields.len());
            let next_tys = concat(&fields, &tys[1..]);
            for row in missing_rows(&specialized, &next_tys, types, limit - out.len()) {
                let (args, rest) = row.split_at(fields.len());
                let mut witness = vec![Pat::Ctor(ctor.clone(), args.to_vec())];
                witness.extend(rest.iter().cloned());
                out.push(witness);
                if out.len() >= limit {
                    return out;
                }
            }
        }
        return out;
    }
    missing_rows(&default_matrix(matrix), &tys[1..], types, limit)
        .into_iter()
        .map(|rest| {
            let mut witness = vec![Pat::Wild];
            witness.extend(rest);
            witness
        })
        .collect()
}

/// Renders `name(payload)` in source syntax: the tuple payload of a
/// multi-field variant as `V(a, b)`, and the payload struct of a
/// struct-like variant as `V { .. }`.
fn render_variant(
    name: &str,
    payload: &Pat,
    rendered: &[String],
    payload_ty: Option<&String>,
    enum_ty: &str,
) -> String {
    let payload_ty = payload_ty.map(String::as_str).unwrap_or("");
    let enum_name = enum_ty.split('[').next().unwrap_or(enum_ty);
    let enum_name = enum_name.rsplit('.').next().unwrap_or(enum_name);
    let payload_struct = crate::ast::struct_variant_payload_name(enum_name, name);
    if payload_ty.split('[').next() == Some(payload_struct.as_str()) {
        return match rendered
            .first()
            .and_then(|text| text.strip_prefix(&payload_struct))
        {
            Some(fields) => format!("{name}{fields}"),
            None => format!("{name} {{ .. }}"),
        };
    }
    if let Some(arity) = tuple_arity(payload_ty).filter(|arity| *arity > 1) {
        return match payload {
            Pat::Wild => format!("{name}({})", vec!["_"; arity].join(", ")),
            _ => {
                let inner = rendered[0]
                    .strip_prefix('(')
                    .and_then(|text| text.strip_suffix(')'))
                    .unwrap_or(&rendered[0]);
                format!("{name}({inner})")
            }
        };
    }
    format!("{}({})", name, rendered.join(", "))
}

/// Number of elements of a `Tuple[..]` type.
fn tuple_arity(ty: &str) -> Option<usize> {
    let inner = ty.strip_prefix("Tuple[")?.strip_suffix(']')?;
    let mut depth = 0usize;
    let mut count = 1;
    for ch in inner.chars() {
        match ch {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => count += 1,
            _ => {}
        }
    }
    Some(count)
}

/// Renders a witness pattern for diagnostics, with every range closed
/// (`-9223372036854775808..=-1`).
pub fn render(pat: &Pat, ty: &str, types: &dyn PatternTypes) -> String {
    render_with(pat, ty, types, false)
}

/// Renders a witness pattern as source for a match arm. A range bound at
/// the end of the type's domain is left open (`..=-1`, `2..`), because the
/// smallest `Int` cannot be written as a literal.
pub fn render_pattern(pat: &Pat, ty: &str, types: &dyn PatternTypes) -> String {
    render_with(pat, ty, types, true)
}

fn render_with(pat: &Pat, ty: &str, types: &dyn PatternTypes, open_bounds: bool) -> String {
    match pat {
        Pat::Wild => "_".to_string(),
        Pat::Or(alternatives) => alternatives
            .iter()
            .map(|alternative| render_with(alternative, ty, types, open_bounds))
            .collect::<Vec<_>>()
            .join(" | "),
        Pat::Ctor(ctor, args) => {
            let fields = types.field_types(ty, ctor);
            let rendered_args = args
                .iter()
                .zip(fields.iter().chain(std::iter::repeat(&"<?>".to_string())))
                .map(|(arg, field_ty)| render_with(arg, field_ty, types, open_bounds))
                .collect::<Vec<_>>();
            match ctor {
                Ctor::Variant(name) if rendered_args.is_empty() => name.clone(),
                Ctor::Variant(name) => {
                    render_variant(name, &args[0], &rendered_args, fields.first(), ty)
                }
                Ctor::Bool(value) => value.to_string(),
                Ctor::Unit => "()".to_string(),
                Ctor::Tuple(_) => format!("({})", rendered_args.join(", ")),
                Ctor::Struct(_) if rendered_args.len() == 1 && types.reads_as_its_field(ty) => {
                    rendered_args[0].clone()
                }
                Ctor::Struct(name) => {
                    let names = types.struct_field_names(ty);
                    if names.iter().all(|name| name.parse::<usize>().is_ok()) && !names.is_empty() {
                        // `Meters(0)`: the fields have no names.
                        let mut values: Vec<_> = names.iter().zip(&rendered_args).collect();
                        values.sort_by_key(|(name, _)| name.parse::<usize>().ok());
                        let values: Vec<_> = values.iter().map(|(_, it)| it.as_str()).collect();
                        return format!("{name}({})", values.join(", "));
                    }
                    let shown = names
                        .iter()
                        .zip(rendered_args.iter())
                        .filter(|(_, value)| value.as_str() != "_")
                        .map(|(field, value)| format!("{field}: {value}"))
                        .collect::<Vec<_>>();
                    if shown.is_empty() {
                        format!("{name} {{ .. }}")
                    } else if shown.len() == names.len() {
                        format!("{name} {{ {} }}", shown.join(", "))
                    } else {
                        format!("{name} {{ {}, .. }}", shown.join(", "))
                    }
                }
                Ctor::Literal(text) => text.clone(),
                Ctor::Range(lo, hi) if lo == hi => types.render_int(ty, *lo),
                Ctor::Range(lo, hi) => {
                    let (min, max) = types
                        .int_domain(ty)
                        .and_then(|domain| Some((domain.first()?.0, domain.last()?.1)))
                        .unwrap_or((i128::MIN, i128::MAX));
                    match (open_bounds && *lo == min, open_bounds && *hi == max) {
                        (true, true) => "_".to_string(),
                        (true, false) => format!("..={}", types.render_int(ty, *hi)),
                        (false, true) => format!("{}..", types.render_int(ty, *lo)),
                        (false, false) => format!(
                            "{}..={}",
                            types.render_int(ty, *lo),
                            types.render_int(ty, *hi)
                        ),
                    }
                }
            }
        }
    }
}

/// The full constructor list of `ty` if every constructor appears in
/// `seen`; `None` if some constructor is missing or the type is infinite.
fn complete_signature(
    ty: &str,
    seen: &BTreeSet<Ctor>,
    types: &dyn PatternTypes,
) -> Option<Vec<Ctor>> {
    let all = types.constructors(ty)?;
    if all.iter().all(|ctor| seen.contains(ctor)) {
        Some(all)
    } else {
        None
    }
}

fn head_constructors(matrix: &[Vec<Pat>]) -> BTreeSet<Ctor> {
    let mut out = BTreeSet::new();
    for row in matrix {
        if let Some(head) = row.first() {
            collect_constructors(head, &mut out);
        }
    }
    out
}

fn collect_constructors(pat: &Pat, out: &mut BTreeSet<Ctor>) {
    match pat {
        Pat::Wild => {}
        Pat::Ctor(ctor, _) => {
            out.insert(ctor.clone());
        }
        Pat::Or(alternatives) => {
            for alternative in alternatives {
                collect_constructors(alternative, out);
            }
        }
    }
}

/// Rows whose head matches `ctor`, with the head replaced by its `arity`
/// sub-patterns.
fn specialize(matrix: &[Vec<Pat>], ctor: &Ctor, arity: usize) -> Vec<Vec<Pat>> {
    let mut out = Vec::new();
    for row in matrix {
        specialize_row(row, ctor, arity, &mut out);
    }
    out
}

fn specialize_row(row: &[Pat], ctor: &Ctor, arity: usize, out: &mut Vec<Vec<Pat>>) {
    let Some((head, rest)) = row.split_first() else {
        return;
    };
    match head {
        Pat::Wild => {
            let mut next = vec![Pat::Wild; arity];
            next.extend(rest.iter().cloned());
            out.push(next);
        }
        Pat::Ctor(head_ctor, args) if ctor_covers(head_ctor, ctor) => {
            let mut next = pad(args, arity);
            next.extend(rest.iter().cloned());
            out.push(next);
        }
        Pat::Ctor(..) => {}
        Pat::Or(alternatives) => {
            for alternative in alternatives {
                let mut expanded = vec![alternative.clone()];
                expanded.extend(rest.iter().cloned());
                specialize_row(&expanded, ctor, arity, out);
            }
        }
    }
}

/// Whether a row headed by `head` matches every value of `ctor`. Ranges
/// are compared after splitting, so a row range either contains a piece or
/// is disjoint from it.
fn ctor_covers(head: &Ctor, ctor: &Ctor) -> bool {
    match (head, ctor) {
        (Ctor::Range(a, b), Ctor::Range(lo, hi)) => a <= lo && hi <= b,
        _ => head == ctor,
    }
}

/// Start points of the pieces the column's ranges divide the values into:
/// each range's first value and the value after its last.
fn range_boundaries(matrix: &[Vec<Pat>]) -> BTreeSet<i128> {
    let mut out = BTreeSet::new();
    for ctor in head_constructors(matrix) {
        if let Ctor::Range(lo, hi) = ctor {
            out.insert(lo);
            if let Some(next) = hi.checked_add(1) {
                out.insert(next);
            }
        }
    }
    out
}

/// `[lo, hi]` cut at every boundary inside it.
fn split_range(lo: i128, hi: i128, boundaries: &BTreeSet<i128>) -> Vec<(i128, i128)> {
    let mut pieces = Vec::new();
    let mut start = lo;
    for &point in boundaries.range((std::ops::Bound::Excluded(lo), std::ops::Bound::Included(hi))) {
        pieces.push((start, point - 1));
        start = point;
    }
    pieces.push((start, hi));
    pieces
}

/// For an integer or `Char` column that mentions a range: the type's
/// domain split at the column's boundaries. `None` for other types, and
/// when the column has only wildcards (then any value works).
fn domain_pieces(
    matrix: &[Vec<Pat>],
    ty: &str,
    types: &dyn PatternTypes,
) -> Option<Vec<(i128, i128)>> {
    let domain = types.int_domain(ty)?;
    let boundaries = range_boundaries(matrix);
    let mentions_range = head_constructors(matrix)
        .iter()
        .any(|ctor| matches!(ctor, Ctor::Range(..)));
    if !mentions_range {
        return None;
    }
    Some(
        domain
            .into_iter()
            .flat_map(|(lo, hi)| split_range(lo, hi, &boundaries))
            .collect(),
    )
}

/// Rows whose head is a wildcard, with the head removed.
fn default_matrix(matrix: &[Vec<Pat>]) -> Vec<Vec<Pat>> {
    let mut out = Vec::new();
    for row in matrix {
        default_row(row, &mut out);
    }
    out
}

fn default_row(row: &[Pat], out: &mut Vec<Vec<Pat>>) {
    let Some((head, rest)) = row.split_first() else {
        return;
    };
    match head {
        Pat::Wild => out.push(rest.to_vec()),
        Pat::Ctor(..) => {}
        Pat::Or(alternatives) => {
            for alternative in alternatives {
                let mut expanded = vec![alternative.clone()];
                expanded.extend(rest.iter().cloned());
                default_row(&expanded, out);
            }
        }
    }
}

/// `args` padded with wildcards (or truncated) to exactly `arity` patterns,
/// so malformed patterns that the checker already reported cannot desync
/// the matrix columns.
fn pad(args: &[Pat], arity: usize) -> Vec<Pat> {
    let mut out = args.iter().take(arity).cloned().collect::<Vec<_>>();
    out.resize(arity, Pat::Wild);
    out
}

fn concat(front: &[String], back: &[String]) -> Vec<String> {
    let mut out = front.to_vec();
    out.extend(back.iter().cloned());
    out
}

#[cfg(test)]
mod tests {
    use super::{is_useful, missing_rows, render, Arms, Ctor, Pat, PatternTypes};

    /// Small type universe: `Color` = Red | Green | Blue, `Option[T]`,
    /// `Bool`, tuples `(A, B)` written `Tuple[A, B]`, struct `Pair` with
    /// fields `a: Bool, b: Color`, and the infinite `Int`.
    struct TestTypes;

    fn args_of(ty: &str) -> Vec<String> {
        let Some(open) = ty.find('[') else {
            return Vec::new();
        };
        let inner = &ty[open + 1..ty.len() - 1];
        let mut out = Vec::new();
        let mut depth = 0;
        let mut start = 0;
        for (idx, ch) in inner.char_indices() {
            match ch {
                '[' => depth += 1,
                ']' => depth -= 1,
                ',' if depth == 0 => {
                    out.push(inner[start..idx].trim().to_string());
                    start = idx + 1;
                }
                _ => {}
            }
        }
        out.push(inner[start..].trim().to_string());
        out
    }

    impl PatternTypes for TestTypes {
        fn constructors(&self, ty: &str) -> Option<Vec<Ctor>> {
            let base = ty.split('[').next().unwrap_or(ty);
            Some(match base {
                "Color" => ["Blue", "Green", "Red"]
                    .iter()
                    .map(|name| Ctor::Variant(name.to_string()))
                    .collect(),
                "Option" => vec![
                    Ctor::Variant("None".to_string()),
                    Ctor::Variant("Some".to_string()),
                ],
                "Bool" => vec![Ctor::Bool(false), Ctor::Bool(true)],
                "Tuple" => vec![Ctor::Tuple(args_of(ty).len())],
                "Pair" => vec![Ctor::Struct("Pair".to_string())],
                _ => return None,
            })
        }

        fn field_types(&self, ty: &str, ctor: &Ctor) -> Vec<String> {
            match ctor {
                Ctor::Variant(name) if name == "Some" => args_of(ty),
                Ctor::Tuple(_) => args_of(ty),
                Ctor::Struct(_) => vec!["Bool".to_string(), "Color".to_string()],
                _ => Vec::new(),
            }
        }

        fn struct_field_names(&self, _ty: &str) -> Vec<String> {
            vec!["a".to_string(), "b".to_string()]
        }
    }

    fn v(name: &str) -> Pat {
        Pat::Ctor(Ctor::Variant(name.to_string()), Vec::new())
    }

    fn some(inner: Pat) -> Pat {
        Pat::Ctor(Ctor::Variant("Some".to_string()), vec![inner])
    }

    fn b(value: bool) -> Pat {
        Pat::Ctor(Ctor::Bool(value), Vec::new())
    }

    fn tuple(items: Vec<Pat>) -> Pat {
        Pat::Ctor(Ctor::Tuple(items.len()), items)
    }

    fn int(value: i64) -> Pat {
        Pat::Ctor(Ctor::Literal(value.to_string()), Vec::new())
    }

    fn analyze(ty: &str, arms: &[Pat]) -> (Vec<usize>, Vec<String>) {
        let tys = vec![ty.to_string()];
        let mut covered = Arms::default();
        let mut unreachable = Vec::new();
        for (idx, arm) in arms.iter().enumerate() {
            if !covered.is_useful(arm, &tys, &TestTypes) {
                unreachable.push(idx);
            }
            covered.push(arm.clone());
        }
        let missing = covered.missing(&tys, &TestTypes);
        let missing = missing.iter().map(|row| render(&row[0], ty, &TestTypes));
        (unreachable, missing.collect())
    }

    #[test]
    fn nested_variants_are_distinct_and_missing_payload_is_reported() {
        let (unreachable, missing) = analyze(
            "Option[Color]",
            &[some(v("Red")), some(v("Green")), v("None")],
        );
        assert!(unreachable.is_empty());
        assert_eq!(missing, vec!["Some(Blue)"]);
    }

    #[test]
    fn literal_then_wildcard_payload_is_reachable() {
        let (unreachable, missing) =
            analyze("Option[Int]", &[some(int(1)), some(Pat::Wild), v("None")]);
        assert!(unreachable.is_empty());
        assert!(missing.is_empty());
    }

    #[test]
    fn tuple_missing_combination_is_reported() {
        let (unreachable, missing) = analyze(
            "Tuple[Color, Bool]",
            &[
                tuple(vec![v("Red"), b(true)]),
                tuple(vec![v("Green"), Pat::Wild]),
                tuple(vec![v("Blue"), Pat::Wild]),
            ],
        );
        assert!(unreachable.is_empty());
        assert_eq!(missing, vec!["(Red, false)"]);
    }

    #[test]
    fn infinite_domains_need_a_wildcard() {
        let (_, missing) = analyze("Int", &[int(1), int(2)]);
        assert_eq!(missing, vec!["_"]);
        let (unreachable, missing) = analyze("Int", &[int(1), Pat::Wild, int(2)]);
        assert_eq!(unreachable, vec![2]);
        assert!(missing.is_empty());
    }

    #[test]
    fn redundant_arms_after_full_coverage_are_unreachable() {
        let (unreachable, missing) = analyze(
            "Option[Color]",
            &[some(Pat::Wild), v("None"), some(v("Red")), Pat::Wild],
        );
        assert_eq!(unreachable, vec![2, 3]);
        assert!(missing.is_empty());
    }

    #[test]
    fn or_patterns_cover_their_alternatives() {
        let (unreachable, missing) = analyze(
            "Color",
            &[Pat::Or(vec![v("Red"), v("Green")]), v("Blue"), v("Red")],
        );
        assert_eq!(unreachable, vec![2]);
        assert!(missing.is_empty());
    }

    #[test]
    fn struct_fields_are_checked_column_by_column() {
        let pair = |a: Pat, b: Pat| Pat::Ctor(Ctor::Struct("Pair".to_string()), vec![a, b]);
        let (_, missing) = analyze(
            "Pair",
            &[
                pair(super::Pat::Ctor(Ctor::Bool(true), Vec::new()), Pat::Wild),
                pair(Pat::Wild, v("Red")),
            ],
        );
        assert_eq!(
            missing,
            vec!["Pair { a: false, b: Blue }", "Pair { a: false, b: Green }"]
        );
    }

    #[test]
    fn empty_match_reports_every_constructor() {
        let (_, missing) = analyze("Color", &[]);
        assert_eq!(missing, vec!["_"]);
        let (_, missing) = analyze("Color", &[v("Red")]);
        assert_eq!(missing, vec!["Blue", "Green"]);
    }

    /// Brute-force reference: enumerate every value of the small types and
    /// check matching directly.
    #[derive(Debug, Clone, PartialEq)]
    enum Value {
        Ctor(Ctor, Vec<Value>),
    }

    fn values(ty: &str, depth: usize) -> Vec<Value> {
        let types = TestTypes;
        let Some(ctors) = types.constructors(ty) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for ctor in ctors {
            let fields = types.field_types(ty, &ctor);
            let mut combos: Vec<Vec<Value>> = vec![Vec::new()];
            for field in &fields {
                let options = if depth == 0 {
                    Vec::new()
                } else {
                    values(field, depth - 1)
                };
                let mut next = Vec::new();
                for combo in &combos {
                    for option in &options {
                        let mut extended = combo.clone();
                        extended.push(option.clone());
                        next.push(extended);
                    }
                }
                combos = next;
            }
            for combo in combos {
                out.push(Value::Ctor(ctor.clone(), combo));
            }
        }
        out
    }

    fn matches(pat: &Pat, value: &Value) -> bool {
        match pat {
            Pat::Wild => true,
            Pat::Or(alternatives) => alternatives.iter().any(|p| matches(p, value)),
            Pat::Ctor(ctor, args) => {
                let Value::Ctor(value_ctor, fields) = value;
                ctor == value_ctor && args.iter().zip(fields.iter()).all(|(p, f)| matches(p, f))
            }
        }
    }

    fn random_pattern(ty: &str, rng: &mut u64, depth: usize) -> Pat {
        *rng = rng
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let roll = (*rng >> 33) % 10;
        let types = TestTypes;
        if roll < 3 || depth == 0 {
            return Pat::Wild;
        }
        let ctors = types.constructors(ty).expect("finite type");
        if roll == 9 && ctors.len() > 1 {
            let a = random_pattern(ty, rng, depth - 1);
            let b = random_pattern(ty, rng, depth - 1);
            return Pat::Or(vec![a, b]);
        }
        let ctor = ctors[((*rng >> 40) as usize) % ctors.len()].clone();
        let fields = types.field_types(ty, &ctor);
        let args = fields
            .iter()
            .map(|field| random_pattern(field, rng, depth - 1))
            .collect();
        Pat::Ctor(ctor, args)
    }

    #[test]
    fn agrees_with_brute_force_on_random_matches() {
        let mut rng = 0x5EED_u64;
        for ty in [
            "Option[Color]",
            "Tuple[Color, Bool]",
            "Option[Tuple[Bool, Color]]",
            "Pair",
        ] {
            let universe = values(ty, 3);
            assert!(!universe.is_empty());
            for _ in 0..300 {
                let arm_count = 1 + (rng % 5) as usize;
                let arms = (0..arm_count)
                    .map(|_| random_pattern(ty, &mut rng, 3))
                    .collect::<Vec<_>>();
                let tys = vec![ty.to_string()];
                let mut matrix: Vec<Vec<Pat>> = Vec::new();
                let mut covered = Arms::default();
                for (idx, arm) in arms.iter().enumerate() {
                    let useful = is_useful(&matrix, std::slice::from_ref(arm), &tys, &TestTypes);
                    let brute_useful = universe.iter().any(|value| {
                        matches(arm, value) && !arms[..idx].iter().any(|p| matches(p, value))
                    });
                    assert_eq!(useful, brute_useful, "{ty}: arms {arms:?} arm {idx}");
                    let of_arms = covered.is_useful(arm, &tys, &TestTypes);
                    assert_eq!(of_arms, brute_useful, "{ty}: arms {arms:?} arm {idx}");
                    matrix.push(vec![arm.clone()]);
                    covered.push(arm.clone());
                }
                let missing = missing_rows(&matrix, &tys, &TestTypes, usize::MAX);
                let uncovered = universe
                    .iter()
                    .filter(|value| !arms.iter().any(|p| matches(p, value)))
                    .collect::<Vec<_>>();
                assert_eq!(missing.is_empty(), uncovered.is_empty(), "{ty}: {arms:?}");
                for row in &missing {
                    // Every witness describes only uncovered values.
                    for value in &universe {
                        if matches(&row[0], value) {
                            assert!(
                                !arms.iter().any(|p| matches(p, value)),
                                "{ty}: witness {:?} matches a covered value",
                                row[0]
                            );
                        }
                    }
                }
                for value in &uncovered {
                    assert!(
                        missing.iter().any(|row| matches(&row[0], value)),
                        "{ty}: uncovered value {value:?} has no witness"
                    );
                }
            }
        }
    }
}
