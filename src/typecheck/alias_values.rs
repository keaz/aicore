//! Values and patterns through a type alias.
//!
//! With `type Spot = Point;` the program can write `Spot { x: 1 }`, and with
//! `type Sort = Kind;` it can write `Sort::One(4)`. The checker looks for an alias where
//! the name has no other meaning, checks the use as one of the type itself, and gives
//! the later passes the name of the type. An alias can also say what the type arguments
//! are, all of them (`type IntPair = Both[Int, Int];`) or only how they belong together
//! (`type Pair[T] = Both[T, T];`), so the value has to have such a type.

use super::*;
use crate::type_names::{generated_name, written};

/// The type that an alias stands for.
#[derive(Debug, Clone)]
pub(super) struct AliasedType {
    /// The type without aliases in it.
    ty: String,
    /// The names of the type parameters of the alias in `ty`, which no program can write.
    params: Vec<String>,
    /// The same names as the declaration of the alias has them.
    generics: Vec<String>,
}

impl AliasedType {
    pub(super) fn base(&self) -> &str {
        base_type_name(&self.ty)
    }

    /// Whether the alias says something about type arguments.
    fn has_type_args(&self) -> bool {
        self.ty.contains('[')
    }

    /// The type with what `known` says about the type parameters of the alias.
    fn with(&self, known: &BTreeMap<String, String>) -> String {
        substitute_type_vars(&self.ty, known, &self.params.iter().cloned().collect())
    }

    /// The type of this form that is nearest to `found`. An error of the program can make
    /// it another one than `found`.
    fn nearest(&self, found: &str) -> String {
        let mut known = BTreeMap::new();
        let params = self.params.iter().cloned().collect();
        infer_generic_bindings(&self.ty, found, &params, &mut known);
        self.with(&known)
    }
}

/// The checker of a use when the alias has its place: it gets the type that the value
/// should have, as far as this is known.
type CheckUse<'f, 'a> = &'f mut dyn FnMut(&mut Checker<'a>, Option<&str>) -> String;

/// Notes the types of the generic function that the call at `node` calls.
#[derive(Debug, Default)]
pub(super) struct WatchedCall {
    node: Option<ir::NodeId>,
    found: Option<(ir::SymbolId, BTreeMap<String, String>)>,
}

impl<'a> Checker<'a> {
    /// The struct or enum that the alias `name` stands for in the current module.
    pub(super) fn aliased_type(&self, name: &str) -> Option<AliasedType> {
        if self.type_aliases.is_empty() || self.is_type_param(name) {
            return None;
        }
        // The name of an alias that is also one of a type parameter is hidden from the
        // types, see `AliasScope::hide_expanded`.
        let hidden = format!("${name}");
        let found = self.type_aliases.get_key_value(name);
        let (key, alias) = found.or_else(|| self.type_aliases.get_key_value(&hidden))?;
        let number = |(index, name): (usize, &String)| generated_name(name, index as u32);
        let params: Vec<_> = alias.generics.iter().enumerate().map(number).collect();
        let ty = match params.is_empty() {
            true => key.clone(),
            false => format!("{key}[{}]", params.join(", ")),
        };
        let found = AliasedType {
            ty: self.normalize_type(&ty),
            params,
            generics: alias.generics.clone(),
        };
        let base = found.base();
        let is_base = |(_, name): &(String, String)| name == base;
        let is_known = matches!(base, "Option" | "Result")
            || self.resolution.module_struct_infos.keys().any(is_base)
            || self.resolution.module_enum_infos.keys().any(is_base);
        is_known.then_some(found)
    }

    /// The enum that the alias in front of `path` stands for, and the name after it, as in
    /// `Sort::One`. `None` when this is no variant.
    fn variant_of_alias(&self, path: &str) -> Option<(AliasedType, String)> {
        let (owner, variant) = split_variant_path(path)?;
        let alias = self.aliased_type(owner)?;
        self.enum_has_variant(alias.base(), variant)
            .then(|| (alias, variant.to_string()))
    }

    /// `Point::SIZE` for the path `Spot::SIZE` with the alias `Spot`.
    pub(super) fn path_behind_alias(&self, path: &str) -> Option<String> {
        let (owner, member) = split_variant_path(path)?;
        let alias = self.aliased_type(owner)?;
        Some(format!("{}::{member}", alias.base()))
    }

    fn enum_has_variant(&self, name: &str, variant: &str) -> bool {
        match name {
            "Option" => matches!(variant, "Some" | "None"),
            "Result" => matches!(variant, "Ok" | "Err"),
            _ => (self.resolution.module_enum_infos.iter())
                .any(|((_, it), info)| it == name && info.variants.contains_key(variant)),
        }
    }

    /// The struct without names for its fields, or without fields, that the bare name
    /// `name` means as an alias.
    pub(super) fn constructor_of_alias(&self, name: &str) -> Option<AliasedType> {
        let found = self.struct_candidates(name).swap_remove(0);
        if self.visible_struct_info(&found).is_some() {
            return None;
        }
        let alias = self.aliased_type(&found)?;
        let info = self.visible_struct_info(alias.base())?;
        (info.shape != crate::ast::StructShape::Named).then_some(alias)
    }

    /// The name of the type or the path at `node` as the program wrote it, where `name` is
    /// the one that the checker knows.
    pub(super) fn name_written_at(&self, node: ir::NodeId, name: &str) -> String {
        match self.names_of_aliases.get(&node) {
            Some(alias) => alias.clone(),
            None => self.user_struct_name(name),
        }
    }

    /// Like [`name_written_at`](Self::name_written_at), for a path that is no struct.
    pub(super) fn path_written_at<'n>(&'n self, node: ir::NodeId, path: &'n str) -> &'n str {
        self.names_of_aliases
            .get(&node)
            .map_or(path, String::as_str)
    }

    /// `error` with the alias at `node` in place of the struct `name` in its message. The
    /// help keeps the struct, because its declaration has to change.
    pub(super) fn with_name_written_at(
        &self,
        mut error: Diagnostic,
        node: ir::NodeId,
        name: &str,
    ) -> Diagnostic {
        if let Some(alias) = self.names_of_aliases.get(&node) {
            for end in [".", "'"] {
                let of_type = format!("'{name}{end}");
                error.message = error.message.replace(&of_type, &format!("'{alias}{end}"));
            }
        }
        error
    }

    fn note_alias(&mut self, node: ir::NodeId, name: &str) {
        self.names_of_aliases
            .insert(node, written(name).into_owned());
    }

    /// Checks `Spot { .. }` and `Sort::Rec { .. }`, where the name begins with an alias.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_literal_of_alias(
        &mut self,
        expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> Option<String> {
        let ir::ExprKind::StructInit { name, fields } = &expr.kind else {
            return None;
        };
        let (alias, new) = match self.variant_of_alias(name) {
            Some((alias, variant)) => {
                let new = format!("{}::{variant}", alias.base());
                (alias, new)
            }
            None => {
                let alias = self.aliased_type(name)?;
                if self.struct_variant_for(name, expected_ty).is_some() {
                    return None;
                }
                let is_enum = self.find_enum(alias.base()).is_some();
                if is_enum || matches!(alias.base(), "Option" | "Result") {
                    return None;
                }
                let new = alias.base().to_string();
                (alias, new)
            }
        };
        let literal = ir::Expr {
            kind: ir::ExprKind::StructInit {
                name: new,
                fields: fields.clone(),
            },
            ..*expr
        };
        self.note_alias(expr.node, name);
        self.expr_rewrites.insert(expr.node, literal.clone());
        let check: CheckUse<'_, 'a> = &mut |this, expected| {
            this.check_expr_with_expected(
                &literal,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                expected,
            )
        };
        Some(self.check_use_of_alias(expr, &alias, expected_ty, check))
    }

    /// Checks `U2` and `Sort::Two`, where the name begins with an alias.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_name_of_alias(
        &mut self,
        expr: &ir::Expr,
        name: &str,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> Option<String> {
        let (alias, kind) = if let Some((alias, variant)) = self.variant_of_alias(name) {
            let new = format!("{}::{variant}", alias.base());
            // A variant with a value is no value itself.
            self.unit_variant_callee(&new)?;
            (alias, ir::ExprKind::Var(new))
        } else {
            let alias = self.constructor_of_alias(name)?;
            let info = self.visible_struct_info(alias.base())?;
            if info.shape != crate::ast::StructShape::Unit {
                return None;
            }
            let kind = ir::ExprKind::StructInit {
                name: alias.base().to_string(),
                fields: Vec::new(),
            };
            (alias, kind)
        };
        let value = ir::Expr { kind, ..*expr };
        self.note_alias(expr.node, name);
        self.expr_rewrites.insert(expr.node, value.clone());
        let check: CheckUse<'_, 'a> = &mut |this, expected| {
            this.check_expr_with_expected(
                &value,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                expected,
            )
        };
        Some(self.check_use_of_alias(expr, &alias, expected_ty, check))
    }

    /// Checks `P2(80)` for the alias `alias` of a struct without names for its fields.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_constructor_of_alias(
        &mut self,
        expr: &ir::Expr,
        name: &str,
        alias: AliasedType,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        let ir::ExprKind::Call { args, .. } = &expr.kind else {
            return "<?>".to_string();
        };
        let shape = self.visible_struct_info(alias.base()).map(|it| it.shape);
        let Some(shape) = shape else {
            return "<?>".to_string();
        };
        self.note_alias(expr.node, name);
        let alias = self.alias_with_written_types(expr, alias, name);
        let base = alias.base().to_string();
        let check: CheckUse<'_, 'a> = &mut |this, expected| {
            this.check_tuple_struct_ctor(
                expr,
                &base,
                shape,
                args,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                expected,
            )
        };
        self.check_use_of_alias(expr, &alias, expected_ty, check)
    }

    /// Checks `Sort::One(4)` and `Pair::of(1, 2)`, where the path begins with an alias.
    /// `None` when the usual rules for a path know the function: those of an alias that
    /// leaves nothing open.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_path_of_alias(
        &mut self,
        expr: &ir::Expr,
        path: &str,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> Option<String> {
        let ir::ExprKind::Call { callee, .. } = &expr.kind else {
            return None;
        };
        let Some((alias, variant)) = self.variant_of_alias(path) else {
            let (owner, member) = split_variant_path(path)?;
            let alias = self.aliased_type(owner)?;
            if let Some(made) = self.type_made_by(&alias, member) {
                self.note_alias(expr.node, path);
                let plain = format!("{}::{member}", alias.base());
                self.rename_path(callee.node, &plain, callee.span);
                let call = associated::call_with_callee(expr, plain);
                let check: CheckUse<'_, 'a> = &mut |this, expected| {
                    this.check_expr_with_expected(
                        &call,
                        locals,
                        allowed_effects,
                        ctx,
                        contract_mode,
                        expected,
                    )
                };
                return Some(self.check_use_of_alias(expr, &made, expected_ty, check));
            }
            if alias.params.is_empty() {
                return None;
            }
            self.note_alias(expr.node, path);
            return Some(self.check_member_of_open_alias(
                expr,
                path,
                member,
                alias,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                expected_ty,
            ));
        };
        self.note_alias(expr.node, path);
        let alias = self.alias_with_written_types(expr, alias, path);
        let plain = format!("{}::{variant}", alias.base());
        self.rename_path(callee.node, &plain, callee.span);
        let mut call = associated::call_with_callee(expr, plain);
        if let ir::ExprKind::Call { type_args, .. } = &mut call.kind {
            type_args.clear();
        }
        let check: CheckUse<'_, 'a> = &mut |this, expected| {
            this.check_expr_with_expected(
                &call,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                expected,
            )
        };
        Some(self.check_use_of_alias(expr, &alias, expected_ty, check))
    }

    /// The result of `Port::try_new` and `Conf::default` when the compiler adds this
    /// function to the type of `alias`. No `impl` has it.
    fn type_made_by(&self, alias: &AliasedType, member: &str) -> Option<AliasedType> {
        let function = format!("{}::{member}", alias.base());
        let ty = match member {
            crate::ir_builder::TRY_NEW => {
                self.owner_of_try_new(&function)?;
                format!("Option[{}]", alias.ty)
            }
            "default" => {
                self.visible_struct_info(alias.base())?;
                if self.choose_method(&function, None, false).is_some() {
                    return None;
                }
                alias.ty.clone()
            }
            _ => return None,
        };
        let alias = alias.clone();
        Some(AliasedType { ty, ..alias })
    }

    /// `alias` with the type arguments of `GW::[Int](3)` in it.
    fn alias_with_written_types(
        &mut self,
        call: &ir::Expr,
        alias: AliasedType,
        path: &str,
    ) -> AliasedType {
        let known = self.explicit_type_args(call, &alias.generics, &written(path));
        if known.is_empty() {
            return alias;
        }
        let types = alias.generics.iter().map(|it| known[it].clone());
        let known = alias.params.iter().cloned().zip(types).collect();
        AliasedType {
            ty: self.normalize_type(&alias.with(&known)),
            params: Vec::new(),
            generics: Vec::new(),
        }
    }

    /// Checks a use of `alias` whose value has a type of this form. `check` can run twice:
    /// a part of the value can say what the type of another part is (`Pair { a: Some(1),
    /// b: None() }`), or that this part is wrong.
    fn check_use_of_alias(
        &mut self,
        expr: &ir::Expr,
        alias: &AliasedType,
        expected_ty: Option<&str>,
        check: CheckUse<'_, 'a>,
    ) -> String {
        if !alias.has_type_args() {
            return check(self, expected_ty);
        }
        let wanted = match expected_ty {
            Some(expected) => alias.nearest(&self.normalize_type(expected)),
            None => alias.with(&BTreeMap::new()),
        };
        let is_known = !contains_unresolved_type(&wanted);
        let expected = is_known.then_some(&*wanted).or(expected_ty);
        let (diagnostics_start, holes_start) = (self.diagnostics.len(), self.typed_holes.len());
        let mut found = check(self, expected);
        let mut meant = alias.nearest(&self.normalize_type(&found));
        if !is_known && meant != self.normalize_type(&found) && found != "<?>" {
            let diagnostics = self.diagnostics[diagnostics_start..].to_vec();
            let holes = self.typed_holes[holes_start..].to_vec();
            found = self.repeat_check(&diagnostics, &holes, |this| check(this, Some(&meant)));
        } else if is_known {
            meant = wanted;
        }
        if found == "<?>" {
            return found;
        }
        if !self.types_compatible(&meant, &found) {
            // The alias says the types, so what cannot be inferred is not the problem.
            let mut new = self.diagnostics.split_off(diagnostics_start);
            let is_here = |it: &Diagnostic| it.spans.iter().any(|at| at.start == expr.span.start);
            new.retain(|it| it.code != "E1212" || !is_here(it));
            let has_error = new.iter().any(is_error);
            self.diagnostics.append(&mut new);
            if !has_error {
                self.report_payload_of_alias(expr, &meant, &found);
            }
            return meant;
        }
        if !contains_unresolved_type(&meant) {
            // The parts of the value do not say all types that the alias has.
            self.expr_type_hints.insert(expr.node, meant.clone());
        }
        meant
    }

    /// `E1216` for `IntOr::Left("x")`: the type `found` of the value is not `meant`.
    fn report_payload_of_alias(&mut self, expr: &ir::Expr, meant: &str, found: &str) {
        let path = self.path_written_at(expr.node, base_type_name(meant));
        let path = path.to_string();
        let variant = split_variant_path(&path).map_or(&*path, |(_, variant)| variant);
        let payload_of = |ty: &str| {
            let ty = self.normalize_type(ty);
            let ctor = match_usefulness::Ctor::Variant(variant.to_string());
            let types = match_usefulness::PatternTypes::field_types(self, &ty, &ctor);
            match types.as_slice() {
                [one] => one.clone(),
                _ => ty,
            }
        };
        let (meant, found) = (payload_of(meant), payload_of(found));
        let place = match &expr.kind {
            ir::ExprKind::Call { args, .. } if args.len() == 1 => args[0].span,
            _ => expr.span,
        };
        let message =
            format!("variant '{path}' payload type mismatch: expected '{meant}', found '{found}'");
        self.diagnostics
            .push(Diagnostic::error("E1216", message, self.file, place));
    }

    /// Checks `Pair::of(1, 2)` with `type Pair[T] = Both[T, T];`: the function is one of
    /// `Both`, for a type of the form that the alias has.
    #[allow(clippy::too_many_arguments)]
    fn check_member_of_open_alias(
        &mut self,
        expr: &ir::Expr,
        path: &str,
        member: &str,
        alias: AliasedType,
        locals: &mut BTreeMap<String, String>,
        allowed_effects: &BTreeSet<String>,
        ctx: &mut ExprContext,
        contract_mode: bool,
        expected_ty: Option<&str>,
    ) -> String {
        let ir::ExprKind::Call {
            callee, type_args, ..
        } = &expr.kind
        else {
            return "<?>".to_string();
        };
        let count = alias.generics.len();
        if !type_args.is_empty() {
            // The first ones belong to the alias, and the function has the others.
            let (of_alias, of_function) = type_args.split_at(count.min(type_args.len()));
            let mut call = expr.clone();
            if let ir::ExprKind::Call { type_args, .. } = &mut call.kind {
                *type_args = of_alias.to_vec();
            }
            let errors = self.error_count();
            let alias = self.alias_with_written_types(&call, alias, path);
            if self.error_count() > errors {
                return "<?>".to_string();
            }
            let mut call = associated::call_with_callee(expr, format!("{}::{member}", alias.ty));
            if let ir::ExprKind::Call { type_args, .. } = &mut call.kind {
                *type_args = of_function.to_vec();
            }
            return self.check_expr_with_expected(
                &call,
                locals,
                allowed_effects,
                ctx,
                contract_mode,
                expected_ty,
            );
        }
        let plain = format!("{}::{member}", alias.base());
        self.rename_path(callee.node, &plain, callee.span);
        let before = std::mem::replace(
            &mut self.watched_call,
            WatchedCall {
                node: Some(expr.node),
                found: None,
            },
        );
        let (diagnostics_start, holes_start) = (self.diagnostics.len(), self.typed_holes.len());
        let ty = self.check_expr_with_expected(
            &associated::call_with_callee(expr, plain),
            locals,
            allowed_effects,
            ctx,
            contract_mode,
            expected_ty,
        );
        let watched = std::mem::replace(&mut self.watched_call, before);
        let owner = watched
            .found
            .and_then(|(function, types)| self.owner_of_method(function, &types));
        let Some(owner) = owner else {
            return ty;
        };
        let meant = alias.nearest(&owner);
        if meant == owner || contains_unresolved_type(&meant) {
            return ty;
        }
        // The path with the type arguments, as `Self::of` has it in an `impl`.
        let call = associated::call_with_callee(expr, format!("{meant}::{member}"));
        let diagnostics = self.diagnostics[diagnostics_start..].to_vec();
        let holes = self.typed_holes[holes_start..].to_vec();
        self.check_again(
            &call,
            &diagnostics,
            &holes,
            expected_ty,
            locals,
            allowed_effects,
            ctx,
            contract_mode,
        )
    }

    /// The type that the `impl` with the method `function` is for, where `types` has the
    /// type parameters of the method.
    fn owner_of_method(
        &self,
        function: ir::SymbolId,
        types: &BTreeMap<String, String>,
    ) -> Option<String> {
        let found = self.program.items.iter().find_map(|item| match item {
            ir::Item::Impl(def) if def.methods.iter().any(|it| it.symbol == function) => Some(def),
            _ => None,
        })?;
        let target = found.target.as_ref().or(found.trait_args.first())?;
        let params = found.generics.iter().map(|it| it.name.clone()).collect();
        let target = self.normalize_type(self.types.get(target)?);
        Some(self.normalize_type(&substitute_type_vars(&target, types, &params)))
    }

    /// Notes the types of a call for [`check_member_of_open_alias`].
    pub(super) fn note_watched_call(
        &mut self,
        node: ir::NodeId,
        function: Option<ir::SymbolId>,
        types: &BTreeMap<String, String>,
    ) {
        if self.watched_call.node == Some(node) {
            self.watched_call.found = function.map(|it| (it, types.clone()));
        }
    }

    /// The pattern `Spot { .. }` or `Sort::One(..)` with the name of the type in place of
    /// the alias. The inner value is an error when it is reported.
    pub(super) fn check_alias_of_pattern(
        &mut self,
        pattern: &ir::Pattern,
        matched_ty: &str,
    ) -> Option<Result<ir::Pattern, ()>> {
        let (alias, new) = self.pattern_without_alias(pattern, matched_ty)?;
        if let ir::PatternKind::Variant { name, .. } | ir::PatternKind::Struct { name, .. } =
            &pattern.kind
        {
            self.note_alias(pattern.node, name);
        }
        if self.refuse_types_of_pattern(pattern, &alias, matched_ty) {
            return Some(Err(()));
        }
        Some(Ok(new))
    }

    /// The alias in front of a pattern for a value of the type `matched_ty`, and the
    /// pattern with the name of the type.
    pub(super) fn pattern_without_alias(
        &self,
        pattern: &ir::Pattern,
        matched_ty: &str,
    ) -> Option<(AliasedType, ir::Pattern)> {
        let (ir::PatternKind::Variant { name, .. } | ir::PatternKind::Struct { name, .. }) =
            &pattern.kind
        else {
            return None;
        };
        let (alias, new) = match split_variant_path(name) {
            Some((owner, variant)) => {
                let alias = self.aliased_type(owner)?;
                let is_struct = self.find_struct(alias.base()).is_some();
                if is_struct
                    || self.names_constant(name) && !self.enum_has_variant(alias.base(), variant)
                {
                    return None;
                }
                let new = format!("{}::{variant}", alias.base());
                (alias, new)
            }
            None => {
                let is_struct = matches!(pattern.kind, ir::PatternKind::Struct { .. });
                // `Move { x }` is the variant of the matched enum.
                if !is_struct || self.is_variant_of(name, matched_ty) {
                    return None;
                }
                let alias = self.aliased_type(name)?;
                let new = alias.base().to_string();
                (alias, new)
            }
        };
        let mut pattern = pattern.clone();
        if let ir::PatternKind::Variant { name, .. } | ir::PatternKind::Struct { name, .. } =
            &mut pattern.kind
        {
            *name = new;
        }
        Some((alias, pattern))
    }

    /// The struct that the alias in the pattern `P2(n)` stands for.
    pub(super) fn note_constructor_pattern(&mut self, pattern: &ir::Pattern, ty: &str) -> bool {
        let ir::PatternKind::Variant { name, .. } = &pattern.kind else {
            return false;
        };
        if name == TUPLE_INTERNAL_NAME || name.contains("::") || self.is_variant_of(name, ty) {
            return false;
        }
        let Some(alias) = self.constructor_of_alias(name) else {
            return false;
        };
        self.note_alias(pattern.node, name);
        self.refuse_types_of_pattern(pattern, &alias, ty)
    }

    /// `E1245` for the pattern `IntPair { .. }` and a value of the type
    /// `Both[Int, String]`. Returns whether there is an error.
    fn refuse_types_of_pattern(
        &mut self,
        pattern: &ir::Pattern,
        alias: &AliasedType,
        matched_ty: &str,
    ) -> bool {
        if !alias.has_type_args() || base_type_name(matched_ty) != alias.base() {
            return false;
        }
        let meant = alias.nearest(matched_ty);
        if self.types_compatible(&meant, matched_ty) {
            return false;
        }
        let name = self.path_written_at(pattern.node, alias.base());
        let message = match name.contains("::") {
            true => format!("variant pattern '{name}' not valid for type '{matched_ty}'"),
            false => {
                format!("struct pattern '{name}' does not match scrutinee type '{matched_ty}'")
            }
        };
        let help = format!(
            "`{}` stands for `{meant}`",
            split_variant_path(name).map_or(name, |(owner, _)| owner)
        );
        self.diagnostics
            .push(Diagnostic::error("E1245", message, self.file, pattern.span).with_help(help));
        true
    }
}
