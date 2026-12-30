//! Constants in patterns: `LIMIT => ..`, `Header::SIZE => ..`, `LOW..=HIGH => ..`.
//!
//! A pattern is checked while the values of the constants are not known yet, because
//! each value can use constants that the check did not see so far. So the check of a
//! pattern only looks at the types and notes the constants. When all values are known,
//! each constant becomes its literal, and the arms of the `match` are compared.

use super::*;
use crate::ast::RangeBound;
use crate::const_eval::{ConstLookup, ConstValue};
use crate::type_names::written;

/// The constants of one pattern, by the names that the pattern has for them.
#[derive(Debug, Clone)]
struct ConstantPattern {
    pattern: ir::Pattern,
    /// `None` when a constant does not fit, which is reported.
    values: Option<Vec<(String, ir::Expr)>>,
    module: Option<String>,
}

/// A `match` with a constant in an arm.
#[derive(Debug, Clone)]
pub(super) struct LateMatch {
    span: crate::span::Span,
    scrutinee_span: crate::span::Span,
    arms: Vec<ir::MatchArm>,
    ty: String,
    /// Whether the arms can be compared with each other.
    compares_arms: bool,
    module: Option<String>,
    /// The function that can get arms with a panic: none in a total function.
    function: Option<String>,
}

/// The patterns with constants, whose values are not known so far.
#[derive(Debug, Default)]
pub(super) struct ConstantPatterns {
    patterns: BTreeMap<ir::NodeId, ConstantPattern>,
    matches: BTreeMap<ir::NodeId, LateMatch>,
    /// The pattern that is a whole arm without a guard, and a name that is free there.
    whole_arm: Option<(ir::NodeId, String)>,
    /// The number of patterns with an error so far.
    pub(super) failed: usize,
}

/// What is known about a pattern with constants when their values are.
#[derive(Debug, Clone)]
struct Literal {
    kind: ir::PatternKind,
    /// The constants, with their values as a program writes them.
    values: BTreeMap<String, String>,
}

/// The literal for each pattern with constants. `None` when one has no value.
type Literals = BTreeMap<ir::NodeId, Option<Literal>>;

/// The literal as a program writes it.
fn shown_literal(kind: &ir::PatternKind) -> String {
    match kind {
        ir::PatternKind::Int(value, _) => value.to_string(),
        ir::PatternKind::Bool(value) => value.to_string(),
        ir::PatternKind::Char(value) => format!("{value:?}"),
        ir::PatternKind::String(value) => format!("{value:?}"),
        _ => "_".to_string(),
    }
}

/// Whether a value of the type `ty` can be the value of a constant in a pattern.
fn has_literal_patterns(ty: &str) -> bool {
    matches!(ty, "Bool" | "Char" | "String") || parse_integer_kind(ty).is_some()
}

/// The pattern that matches the value of a constant.
fn literal_pattern(value: ConstValue) -> Option<ir::PatternKind> {
    match value {
        ConstValue::Int { value, .. } => Some(ir::PatternKind::Int(value, None)),
        ConstValue::Bool(value) => Some(ir::PatternKind::Bool(value)),
        ConstValue::Char(value) => Some(ir::PatternKind::Char(value)),
        ConstValue::String(value) => Some(ir::PatternKind::String(value)),
        // The value inside of a refinement type.
        ConstValue::Struct(mut fields) if fields.len() == 1 => literal_pattern(fields.pop()?),
        ConstValue::Struct(_)
        | ConstValue::List(_)
        | ConstValue::Float { .. }
        | ConstValue::Unit => None,
    }
}

impl Checker<'_> {
    /// Whether the pattern `name` without a payload means a constant when the matched
    /// type has no variant of that name.
    pub(super) fn names_constant(&self, name: &str) -> bool {
        match name.contains("::") {
            true => {
                let behind_alias = self.path_behind_alias(name);
                let name = behind_alias.as_deref().unwrap_or(name);
                self.functions.get(name).is_some_and(|it| it.is_const)
            }
            false => self.const_types.contains_key(name),
        }
    }

    /// Whether `pattern` is a constant and not a variant of `ty`.
    pub(super) fn is_constant_pattern(&self, pattern: &ir::Pattern, ty: &str) -> bool {
        let ir::PatternKind::Variant { name, args } = &pattern.kind else {
            return false;
        };
        let variant = split_variant_path(name).map_or(name.as_str(), |(_, variant)| variant);
        args.is_empty() && self.names_constant(name) && !self.is_variant_of(variant, ty)
    }

    /// The variant of `ty` that a pattern means, when its name was replaced by the one
    /// of a constant: two modules have a constant with this name.
    pub(super) fn variant_named_like_constant(
        &self,
        pattern: &ir::Pattern,
        ty: &str,
    ) -> Option<ir::Pattern> {
        let ir::PatternKind::Variant { name, args } = &pattern.kind else {
            return None;
        };
        if !args.is_empty() || !self.const_types.contains_key(name) {
            return None;
        }
        let short = written(name);
        if short == name.as_str() || !self.is_variant_of(&short, ty) {
            return None;
        }
        Some(ir::Pattern {
            node: pattern.node,
            kind: ir::PatternKind::Variant {
                name: short.into_owned(),
                args: Vec::new(),
            },
            span: pattern.span,
        })
    }

    /// Whether `pattern` has a part that can be a constant.
    fn has_constant(&self, pattern: &ir::Pattern) -> bool {
        match &pattern.kind {
            ir::PatternKind::Variant { name, args } if args.is_empty() => self.names_constant(name),
            ir::PatternKind::Variant { args, .. } => args.iter().any(|it| self.has_constant(it)),
            ir::PatternKind::Or { patterns } => patterns.iter().any(|it| self.has_constant(it)),
            ir::PatternKind::Struct { fields, .. } => {
                fields.iter().any(|it| self.has_constant(&it.pattern))
            }
            ir::PatternKind::Binding { pattern, .. } => self.has_constant(pattern),
            ir::PatternKind::Range { start, end, .. } => {
                let mut bounds = start.iter().chain(end);
                bounds.any(|it| matches!(it, RangeBound::Const { .. }))
            }
            _ => false,
        }
    }

    /// Whether the arms can only be compared when the values of constants are known.
    pub(super) fn has_constant_arm(&self, arms: &[ir::MatchArm]) -> bool {
        arms.iter().any(|arm| self.has_constant(&arm.pattern))
    }

    /// Notes the arm whose pattern is checked next. `matched` is the text of the
    /// `match`, which is none for an `if let`: that one has no guard.
    pub(super) fn enter_arm_of_match(&mut self, span: crate::span::Span, arm: &ir::MatchArm) {
        self.constant_patterns.whole_arm = None;
        let is_constant =
            matches!(&arm.pattern.kind, ir::PatternKind::Variant { args, .. } if args.is_empty());
        let source = self.source.as_deref();
        let text = source.and_then(|source| source.get(span.start..span.end));
        if !is_constant || arm.guard.is_some() || !text.is_some_and(|it| it.starts_with("match")) {
            return;
        }
        let used = crate::ownership::free_variables_of_arm(arm);
        let names = ["value", "matched", "matched_value"];
        if let Some(free) = names.into_iter().find(|name| !used.contains(*name)) {
            self.constant_patterns.whole_arm = Some((arm.pattern.node, free.to_string()));
        }
    }

    /// The expression that is the constant `name` at `span`, and its type.
    fn check_constant_name(
        &mut self,
        name: &str,
        span: crate::span::Span,
    ) -> Option<(ir::Expr, String)> {
        let errors = self.error_count();
        let expr = ir::Expr {
            node: self.synthetic_node(),
            kind: ir::ExprKind::Var(name.to_string()),
            span,
        };
        let ty = self.check_expr(
            &expr,
            &mut BTreeMap::new(),
            &BTreeSet::new(),
            &mut ExprContext::default(),
            false,
        );
        let ty = self.normalize_type(&ty);
        (self.error_count() == errors).then_some((expr, ty))
    }

    /// Checks that the constant `name` fits in a pattern for a value of type `ty`, and
    /// gives its expression.
    fn check_constant_type(
        &mut self,
        name: &str,
        span: crate::span::Span,
        ty: &str,
        whole_arm: Option<&str>,
    ) -> Option<ir::Expr> {
        let (expr, found) = self.check_constant_name(name, span)?;
        let base = self.base_or_self(ty);
        let found_base = self.base_or_self(&found);
        if base == found_base && has_literal_patterns(&base) {
            return Some(expr);
        }
        // The matched value has an error of its own.
        if contains_unresolved_type(ty) && self.error_count() > 0 {
            return None;
        }
        let name = written(name).into_owned();
        // The matched type decides between a constant and a variant of the same name.
        let variants = self.find_variants(&name);
        let enums = variants.iter().map(|it| written(&it.enum_name));
        let enums: Vec<_> = enums.map(|name| format!("'{name}'")).collect();
        let message = match base == found_base {
            true => format!(
                "constant '{name}' has the type '{}', and only a constant that is an integer, `Bool`, `Char` or `String` can be a pattern",
                written(&found)
            ),
            false => format!(
                "constant '{name}' has the type '{}', but the matched value is '{}'",
                written(&found),
                written(ty)
            ),
        };
        let message = match enums.is_empty() {
            true => message,
            false => format!(
                "{message}; '{name}' is also a variant of {}",
                enums.join(" and ")
            ),
        };
        let mut error = Diagnostic::error("E1394", message, self.file, span);
        let are_integers =
            parse_integer_kind(&base).is_some() && parse_integer_kind(&found_base).is_some();
        let value = whole_arm.unwrap_or("value");
        let guard = match are_integers {
            _ if base == found_base => Some(format!("{value} if {value} == {name}")),
            true if self.types_compatible(&base, &found_base) => {
                Some(format!("{value} if {value} == {name} as {base}"))
            }
            true if self.types_compatible(&found_base, &base) => {
                Some(format!("{value} if {value} as {found_base} == {name}"))
            }
            _ => None,
        };
        let has_refined_type = base != ty || found_base != found;
        error = match guard {
            Some(guard) => {
                let error =
                    error.with_help(format!("compare the value in a guard: `{guard} => ..`"));
                match whole_arm.is_some() && !has_refined_type {
                    true => error.with_fix(SuggestedFix {
                        message: "compare the value in a guard".to_string(),
                        replacement: Some(guard),
                        start: Some(span.start),
                        end: Some(span.end),
                        confidence: Confidence::Certain,
                    }),
                    false => error,
                }
            }
            None => error.with_help(format!(
                "use a constant of the type '{}', or give '{name}' this type",
                written(ty)
            )),
        };
        self.diagnostics.push(error);
        None
    }

    /// Checks the pattern `pattern`, which is a constant, for a value of type `ty`.
    pub(super) fn check_constant_pattern(&mut self, pattern: &ir::Pattern, ty: &str) {
        let ir::PatternKind::Variant { name, .. } = &pattern.kind else {
            return;
        };
        let whole_arm = self.constant_patterns.whole_arm.clone();
        let whole_arm = whole_arm.filter(|(node, _)| *node == pattern.node);
        let whole_arm = whole_arm.as_ref().map(|(_, free)| free.as_str());
        let value = self.check_constant_type(name, pattern.span, ty, whole_arm);
        self.note_constants(pattern, value.map(|value| vec![(name.clone(), value)]));
    }

    /// Checks the constants at the ends of the range `pattern`. Returns whether the range
    /// has one, so that its ends are compared later.
    pub(super) fn check_constant_bounds(&mut self, pattern: &ir::Pattern, ty: &str) -> bool {
        let ir::PatternKind::Range { start, end, .. } = &pattern.kind else {
            return false;
        };
        let bounds = start.iter().chain(end).filter_map(|bound| match bound {
            RangeBound::Const { name, span } => Some((name, *span)),
            _ => None,
        });
        let bounds: Vec<_> = bounds.collect();
        if bounds.is_empty() {
            return false;
        }
        let mut values = Some(Vec::new());
        for (name, span) in bounds {
            let value = match self.names_constant(name) {
                true => self.check_constant_type(name, span, ty, None),
                false => {
                    self.report_unknown_constant(name, span, ty);
                    None
                }
            };
            values = values.zip(value).map(|(mut values, value)| {
                values.push((name.clone(), value));
                values
            });
        }
        let is_ordered = ty == "Char" || parse_integer_kind(ty).is_some();
        if values.is_some() && !is_ordered {
            let message =
                format!("range pattern requires an integer or Char scrutinee, found '{ty}'");
            self.diagnostics
                .push(Diagnostic::error("E1234", message, self.file, pattern.span));
            values = None;
        }
        self.note_constants(pattern, values);
        true
    }

    fn note_constants(&mut self, pattern: &ir::Pattern, values: Option<Vec<(String, ir::Expr)>>) {
        self.constant_patterns.failed += usize::from(values.is_none());
        let constant = ConstantPattern {
            pattern: pattern.clone(),
            values,
            module: self.current_module.clone(),
        };
        self.constant_patterns
            .patterns
            .insert(pattern.node, constant);
    }

    /// The constant with a name close to `name` that is a pattern for a value of `ty`.
    pub(super) fn constant_close_to(&self, name: &str, ty: &str) -> Option<String> {
        let base = self.base_or_self(&self.normalize_type(ty));
        if !has_literal_patterns(&base) {
            return None;
        }
        let mut names = self.visible_constants();
        names.retain(|name| {
            let ty = self.const_types.get(*name);
            ty.is_some_and(|ty| self.base_or_self(&self.normalize_type(ty)) == base)
        });
        crate::suggest::closest_name(name, names)
    }

    /// The module constants that the current module can use.
    fn visible_constants(&self) -> BTreeSet<&str> {
        let items = self.program.items.iter().enumerate();
        let constants = items.filter_map(|(index, item)| {
            let ir::Item::Function(func) = item else {
                return None;
            };
            let name = decode_internal_const(&func.name)?;
            let module = self.module_name_for_item(index);
            self.module_is_imported_in_current_scope(&module)
                .then_some(name)
        });
        constants.collect()
    }

    /// Notes that the name `pattern` is unknown, so nobody knows which values its arm has.
    pub(super) fn note_unknown_constant(&mut self, pattern: &ir::Pattern, ty: &str) {
        if has_literal_patterns(&self.base_or_self(&self.normalize_type(ty))) {
            self.note_constants(pattern, None);
        }
    }

    fn report_unknown_constant(&mut self, name: &str, span: crate::span::Span, ty: &str) {
        let message = format!("unknown constant '{}' in a range pattern", written(name));
        let error = Diagnostic::error("E1394", message, self.file, span);
        let error = match self.constant_close_to(name, ty) {
            Some(close) => {
                let place = Some((span.start, span.end));
                Self::with_did_you_mean(error, name, &close, place)
            }
            None => error.with_help("declare a `const` with this name, or write the value"),
        };
        self.diagnostics.push(error);
    }

    /// `E1393`: the new variable `name` has the name of a constant. A pattern reads a
    /// name that starts with a small letter as a variable, which matches every value.
    pub(super) fn warn_variable_like_constant(&mut self, name: &str, span: crate::span::Span) {
        if !self.const_types.contains_key(name) || !self.visible_constants().contains(name) {
            return;
        }
        let message =
            format!("'{name}' is a new variable here, which matches every value, and not the constant '{name}'");
        let help = format!(
            "compare the value in a guard: `value if value == {name}`, or write the name of the constant with capital letters"
        );
        self.diagnostics
            .push(Diagnostic::warning("E1393", message, self.file, span).with_help(help));
    }

    /// Notes the `match` `expr`, whose arms are compared when the values are known.
    pub(super) fn check_match_later(
        &mut self,
        expr: &ir::Expr,
        scrutinee_span: crate::span::Span,
        arms: &[ir::MatchArm],
        ty: &str,
        compares_arms: bool,
    ) {
        let is_total = self.total.is_some();
        let late = LateMatch {
            span: expr.span,
            scrutinee_span,
            arms: arms.to_vec(),
            ty: ty.to_string(),
            compares_arms,
            module: self.current_module.clone(),
            function: self.current_function.clone().filter(|_| !is_total),
        };
        self.constant_patterns.matches.insert(expr.node, late);
    }

    /// Replaces the constants in patterns by their values, and compares the arms of each
    /// `match` that has one.
    pub(super) fn finish_constant_patterns(&mut self) {
        let patterns = std::mem::take(&mut self.constant_patterns.patterns);
        let matches = std::mem::take(&mut self.constant_patterns.matches);
        let previous_module = self.current_module.clone();
        let previous_function = self.current_function.take();
        let mut literals = BTreeMap::new();
        for (node, constant) in patterns {
            self.current_module.clone_from(&constant.module);
            self.activate_module_file(constant.module.as_deref());
            let literal = self.pattern_with_values(&constant);
            if let Some(literal) = &literal {
                self.rewrite_constant(&constant.pattern, literal.kind.clone());
            }
            literals.insert(node, literal);
        }
        for late in matches.into_values() {
            self.current_module.clone_from(&late.module);
            self.activate_module_file(late.module.as_deref());
            self.current_function.clone_from(&late.function);
            self.compare_arms(late, &literals);
        }
        self.current_module = previous_module;
        self.current_function = previous_function;
    }

    /// The pattern with literals in place of its constants. `None` when a constant has no
    /// value, which is reported.
    fn pattern_with_values(&mut self, constant: &ConstantPattern) -> Option<Literal> {
        let mut values = BTreeMap::new();
        for (name, expr) in constant.values.as_ref()? {
            let errors = self.error_count();
            let found = self.look_up_constant(expr, &BTreeMap::new(), &mut Vec::new());
            let value = match found {
                ConstLookup::Value(value) => literal_pattern(value),
                _ => None,
            };
            let Some(value) = value else {
                // The error of the constant itself is reported at its declaration.
                if self.error_count() == errors && !self.fails_at_declaration(name) {
                    let name = written(name);
                    let message = format!(
                        "the value of the constant '{name}' depends on a type parameter, so it cannot be a pattern"
                    );
                    let help = format!("compare the value in a guard: `value if value == {name}`");
                    self.activate_module_file(constant.module.as_deref());
                    self.diagnostics.push(
                        Diagnostic::error("E1394", message, self.file, expr.span).with_help(help),
                    );
                }
                return None;
            };
            values.insert(name.clone(), value);
        }
        self.activate_module_file(constant.module.as_deref());
        let shown = values
            .iter()
            .map(|(name, value)| (written(name).into_owned(), shown_literal(value)));
        let shown = shown.collect();
        let ir::PatternKind::Range {
            start,
            end,
            inclusive,
        } = &constant.pattern.kind
        else {
            let kind = values.into_values().next()?;
            return Some(Literal {
                kind,
                values: shown,
            });
        };
        let with_value = |bound: &RangeBound| match bound {
            RangeBound::Const { name, .. } => match values.get(name)? {
                ir::PatternKind::Int(value, _) => Some(RangeBound::Int(*value)),
                ir::PatternKind::Char(value) => Some(RangeBound::Char(*value)),
                _ => None,
            },
            other => Some(other.clone()),
        };
        let bounds = [start, end].map(|bound| match bound {
            Some(bound) => with_value(bound).map(Some),
            None => Some(None),
        });
        let [Some(low), Some(high)] = bounds else {
            return None;
        };
        let is_empty = is_empty_range(low.as_ref(), high.as_ref(), *inclusive);
        if is_empty {
            let range = crate::ast::render_range_pattern(start.as_ref(), end.as_ref(), *inclusive);
            self.report_empty_range(&written(&range), constant.pattern.span);
        }
        Some(Literal {
            kind: ir::PatternKind::Range {
                start: low,
                end: high,
                inclusive: *inclusive,
            },
            values: shown,
        })
    }

    /// Whether the constant `name` has an error at its declaration.
    fn fails_at_declaration(&self, name: &str) -> bool {
        match self.functions.get(name).filter(|it| it.is_const) {
            Some(sig) => sig.generic_params.is_empty(),
            None => true,
        }
    }

    /// Code generation gets the literal `kind` in place of the constant `pattern`.
    fn rewrite_constant(&mut self, pattern: &ir::Pattern, kind: ir::PatternKind) {
        // The pattern for the value inside of a refinement type.
        if let Some(ir::PatternKind::Struct { fields, .. }) = self
            .pattern_rewrites
            .get_mut(&pattern.node)
            .map(|it| &mut it.kind)
        {
            if let [field] = fields.as_mut_slice() {
                field.pattern.kind = kind;
                return;
            }
        }
        let literal = ir::Pattern {
            node: pattern.node,
            kind,
            span: pattern.span,
        };
        self.pattern_rewrites.insert(pattern.node, literal);
    }

    /// `pattern` with literals for constants. `None` when one has no value. The values
    /// of the constants go into `values`.
    fn with_literals(
        &self,
        pattern: &ir::Pattern,
        literals: &Literals,
        values: &mut BTreeMap<String, String>,
    ) -> Option<ir::Pattern> {
        let mut pattern = pattern.clone();
        if let Some(literal) = self.literal_of(pattern.node, literals) {
            let literal = literal.as_ref()?;
            pattern.kind = literal.kind.clone();
            values.extend(literal.values.clone());
            return Some(pattern);
        }
        match &mut pattern.kind {
            ir::PatternKind::Variant { args: parts, .. }
            | ir::PatternKind::Or { patterns: parts } => {
                for part in parts {
                    *part = self.with_literals(part, literals, values)?;
                }
            }
            ir::PatternKind::Struct { fields, .. } => {
                for field in fields {
                    field.pattern = self.with_literals(&field.pattern, literals, values)?;
                }
            }
            ir::PatternKind::Binding { pattern, .. } => {
                **pattern = self.with_literals(pattern, literals, values)?;
            }
            _ => {}
        }
        // A variant with the name of a constant.
        if let ir::PatternKind::Variant { name, args } = &mut pattern.kind {
            if args.is_empty() && self.const_types.contains_key(name) {
                *name = written(name).into_owned();
            }
        }
        Some(pattern)
    }

    /// The literal for the constant at `node`, which can be the pattern for the contents
    /// of a box.
    fn literal_of<'l>(
        &self,
        node: ir::NodeId,
        literals: &'l Literals,
    ) -> Option<&'l Option<Literal>> {
        if let Some(literal) = literals.get(&node) {
            return Some(literal);
        }
        match &self.pattern_rewrites.get(&node)?.kind {
            ir::PatternKind::Struct { name, fields, .. } if name == BOX_TYPE => {
                let [field] = fields.as_slice() else {
                    return None;
                };
                self.literal_of(field.pattern.node, literals)
            }
            _ => None,
        }
    }

    /// Reports the arms of `late` that are never reached, and the values without an arm.
    fn compare_arms(&mut self, late: LateMatch, literals: &Literals) {
        let mut patterns = Vec::new();
        for arm in &late.arms {
            let mut values = BTreeMap::new();
            let Some(pattern) = self.with_literals(&arm.pattern, literals, &mut values) else {
                return;
            };
            patterns.push((pattern, values));
        }
        let column = vec![late.ty.clone()];
        let mut covered = match_usefulness::Arms::default();
        let mut earlier = Vec::new();
        for (arm, (pattern, values)) in late.arms.iter().zip(&patterns) {
            let row = self.pattern_to_usefulness(pattern, &late.ty);
            if late.compares_arms && !covered.is_useful(&row, &column, self) {
                let equal = earlier.iter().find(|(other, _)| *other == row);
                let reason = reason_of_unreachable_arm(values, equal.map(|(_, values)| *values));
                self.report_unreachable_arm(arm, reason.as_deref());
            }
            if arm.guard.is_none() {
                earlier.push((row.clone(), values));
                covered.push(row);
            }
        }
        let fixes = std::mem::take(&mut self.pending_match_arm_fixes);
        self.report_missing_match_patterns(
            late.span,
            late.scrutinee_span,
            &late.arms,
            &late.ty,
            &covered,
        );
        let new_fixes = std::mem::replace(&mut self.pending_match_arm_fixes, fixes);
        let Some(function) = &late.function else {
            return;
        };
        for span in new_fixes {
            self.match_arm_panic_sites
                .push((function.clone(), self.file.to_string(), span));
        }
    }
}

/// Why no value reaches an arm with the constants `values`. `equal` has the constants of
/// an earlier arm with the same values.
fn reason_of_unreachable_arm(
    values: &BTreeMap<String, String>,
    equal: Option<&BTreeMap<String, String>>,
) -> Option<String> {
    let mut constants = values.clone();
    constants.extend(equal.cloned().unwrap_or_default());
    let first = constants.values().next()?;
    let is_one_value = constants.values().all(|value| value == first);
    if equal.is_some() && constants.len() > 1 && is_one_value {
        let names: Vec<_> = constants.keys().map(|name| format!("'{name}'")).collect();
        return Some(format!(
            "{} have the same value {first}",
            names.join(" and ")
        ));
    }
    let facts = constants
        .iter()
        .map(|(name, value)| format!("'{name}' is {value}"));
    let facts = facts.collect::<Vec<_>>().join(", ");
    Some(format!("earlier arms match its values, and {facts}"))
}

/// Whether no value is in the range between two literals.
pub(super) fn is_empty_range(
    start: Option<&RangeBound>,
    end: Option<&RangeBound>,
    inclusive: bool,
) -> bool {
    let as_number = |bound: &RangeBound| match bound {
        RangeBound::Int(value) => Some(*value),
        RangeBound::Char(value) => Some(crate::ast::IntPatternValue::new(
            false,
            u128::from(u32::from(*value)),
        )),
        RangeBound::Const { .. } => None,
    };
    match (start.and_then(as_number), end.and_then(as_number)) {
        (Some(low), Some(high)) if inclusive => low > high,
        (Some(low), Some(high)) => low >= high,
        _ => false,
    }
}
