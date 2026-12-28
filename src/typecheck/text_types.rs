//! Finds the types of values that a text shows before another use says what they are.
//!
//! `f"{v}"` shows a value of each type. An open `v` becomes a `String` there, which is
//! right when nothing else says its type. In `let v = make(); let s = f"{v}"; half(v)` the
//! later use says that it is a `Float`. So a program in which a text decides a type is
//! checked again: once with texts that say nothing, which finds the types that the other
//! uses say, and once with these types from the start.

use super::*;

#[cfg(test)]
mod tests;

#[cfg(test)]
thread_local! {
    pub(super) static BODY_CHECKS: Cell<usize> = const { Cell::new(0) };
}

/// A local name in one function: the function, the start of its `let` or of its pattern,
/// and the name.
type Binding = (Option<ir::SymbolId>, usize, String);

/// The types that the uses of names say, without the texts.
#[derive(Debug, Clone, Default)]
pub(crate) struct TypesOfUses {
    names: BTreeMap<Binding, String>,
    /// The parameters with the type `_`, by function and position.
    params: BTreeMap<(ir::SymbolId, usize), String>,
}

#[derive(Default)]
pub(super) struct TextTypes {
    /// Whether a text said the type of an open name.
    is_deciding: bool,
    /// A probe runs just these bodies. The complete check makes sure that no
    /// other body could have supplied a type to the silent pass.
    probe: Option<BTreeSet<ir::SymbolId>>,
    expected: Option<BTreeSet<ir::SymbolId>>,
    missed: bool,
    original: BTreeMap<String, FnSig>,
    /// Whether texts say nothing, to find what the other uses say.
    is_silent: bool,
    found: TypesOfUses,
    pub(super) known: TypesOfUses,
}

/// The declarations that can change and the bodies that can say their types. The
/// ordinary pass still checks every body once, in order. The two probes only find
/// evidence for it. They never supply diagnostics, rewrites or effects.
struct Probe {
    bodies: BTreeSet<ir::SymbolId>,
}

impl Probe {
    fn for_text(checker: &Checker<'_>) -> Option<Self> {
        let functions = || {
            checker
                .program
                .items
                .iter()
                .flat_map(ir::Item::functions_with_code)
        };
        let is_open = |ty: &ir::TypeId| {
            checker
                .types
                .get(ty)
                .is_none_or(|ty| contains_unresolved_type(ty))
        };
        let mut open = BTreeSet::new();
        let mut bodies = BTreeSet::new();
        let mut has_text = false;
        if checker
            .types
            .values()
            .any(|ty| contains_unresolved_type(ty))
        {
            for func in functions() {
                if is_open(&func.ret_type) || func.params.iter().any(|p| is_open(&p.ty)) {
                    if !open.insert(func.name.as_str()) {
                        return None;
                    }
                    bodies.insert(func.symbol);
                }
            }
        }
        // A generic result such as None can leave a local open even when
        // every signature in the program is closed.
        let mut callers = BTreeMap::<String, Vec<_>>::new();
        for func in functions() {
            let mut shows_value = false;
            // In a straight-line body with a closed signature and no open
            // bindings, even a text cannot decide a type.
            let mut can_bind = func.body.stmts.iter().any(|stmt| {
                matches!(stmt, ir::Stmt::Let { ty, expr, .. }
                    if ty.as_ref().is_none_or(is_open)
                        && !matches!(expr.kind, ir::ExprKind::TemplateLiteral { .. }))
            });
            let mut visit = |expr: &ir::Expr| {
                let name = match &expr.kind {
                    ir::ExprKind::TemplateLiteral { args, .. } => {
                        shows_value |= !args.is_empty();
                        return;
                    }
                    ir::ExprKind::Match { .. }
                    | ir::ExprKind::Closure { .. }
                    | ir::ExprKind::If { .. }
                    | ir::ExprKind::While { .. }
                    | ir::ExprKind::Loop { .. }
                    | ir::ExprKind::Block { .. }
                    | ir::ExprKind::UnsafeBlock { .. } => {
                        can_bind = true;
                        return;
                    }
                    ir::ExprKind::Var(name) => name,
                    ir::ExprKind::FieldAccess { field, .. } => field,
                    _ => return,
                };
                // Include references to a function as a value, too. A shadowing
                // local can only add a body to this set.
                if !open.is_empty() && checker.functions.contains_key(name) {
                    callers.entry(name.clone()).or_default().push(func);
                }
                if open.contains(name.as_str()) {
                    bodies.insert(func.symbol);
                }
            };
            crate::ownership::visit_block(&func.body, &mut visit);
            for condition in func.requires.iter().chain(&func.ensures) {
                crate::ownership::visit_expr(condition, &mut visit);
            }
            if shows_value && (can_bind || bodies.contains(&func.symbol)) {
                has_text = true;
                bodies.insert(func.symbol);
            }
        }
        if !has_text || bodies.len() == functions().count() {
            return None;
        }

        // A projection may rewrite even a signature with no written holes. In that
        // case start each pass from the declarations as written.
        if checker
            .types
            .values()
            .any(|ty| projection::has_projection(ty))
        {
            return None;
        }
        // A caller with a closed signature cannot propagate the inference any
        // farther. Still inspect its callers for a cycle back to an open function.
        let mut pending = open.iter().copied().collect::<Vec<_>>();
        let mut seen = BTreeSet::new();
        while let Some(name) = pending.pop() {
            if seen.insert(name) {
                for caller in callers.get(name).into_iter().flatten() {
                    if open.contains(caller.name.as_str()) {
                        return None;
                    }
                    pending.push(caller.name.as_str());
                }
            }
        }
        for name in open {
            checker.functions.get(name)?;
            if checker
                .resolution
                .function_modules
                .get(name)
                .is_some_and(|modules| modules.len() > 1)
            {
                return None;
            }
        }
        Some(Self { bodies })
    }
}

impl TextTypes {
    /// Only probes return their tables, so only they need an undo log.
    pub(super) fn before_inference(&mut self, name: &str, sig: &FnSig) {
        if self.is_probe() {
            self.original
                .entry(name.to_owned())
                .or_insert_with(|| sig.clone());
        }
    }

    pub(super) fn note_open_binding(&mut self, symbol: Option<ir::SymbolId>) {
        if let Some(expected) = &self.expected {
            self.missed |= symbol.is_none_or(|s| !expected.contains(&s));
        }
    }

    pub(super) fn skips(&self, symbol: ir::SymbolId) -> bool {
        self.probe
            .as_ref()
            .is_some_and(|bodies| !bodies.contains(&symbol))
    }

    pub(super) fn is_probe(&self) -> bool {
        self.probe.is_some()
    }
}

impl Checker<'_> {
    /// Reuse immutable indexes, restoring the signatures a body or call could
    /// have changed. All per-pass inference and diagnostic state starts empty.
    fn restart(mut self) -> Self {
        self.functions.extend(self.text_types.original);
        let around = drop_effects::Surroundings {
            resolution: self.resolution,
            file: self.entry_file,
            item_modules: self.item_modules,
            module_files: self.module_files,
            sources: self.open_sources,
        };
        let tables = DeclarationTables {
            types: self.types,
            functions: self.functions,
            module_functions: self.module_functions,
            function_module_by_symbol: self.function_module_by_symbol,
            generic_arity: self.generic_arity,
            type_aliases: self.type_aliases,
            separated_types: self.separated_types,
            const_types: self.const_types,
            total_fns: self.total_fns,
            functions_without_effects: self.functions_without_effects,
            function_names_by_symbol: self.function_names_by_symbol,
            effect_index: self.effect_index,
        };
        Self::with_tables(self.program, around, tables)
    }
}

/// Use the same default and silent rules as full inference. If the complete result
/// has errors, the old choice depends on both error counts. Never compare a partial
/// count with a complete one.
pub(super) fn check<'a>(new_checker: impl Fn() -> Checker<'a>) -> TypecheckOutput {
    let mut checker = new_checker();
    let Some(plan) = Probe::for_text(&checker) else {
        return check_all(checker, new_checker);
    };
    checker.text_types.probe = Some(plan.bodies.clone());
    checker.run();
    let decides = checker.text_types.is_deciding && checker.diagnostics_at_stop.is_none();
    let mut checker = checker.restart();
    if !decides {
        return check_all(checker, new_checker);
    }
    checker.text_types.probe = Some(plan.bodies.clone());
    checker.text_types.is_silent = true;
    checker.run();
    if checker.diagnostics_at_stop.is_some() {
        return check_all(checker.restart(), new_checker);
    }
    let known = checker.types_of_uses();
    let mut checker = checker.restart();
    checker.text_types.known = known;
    checker.text_types.expected = Some(plan.bodies);
    checker.run();
    let missed = checker.text_types.missed;
    let last = checker.finish();
    if missed || last.is_stopped || last.diagnostics.iter().any(is_error) {
        return check_all(new_checker(), new_checker);
    }
    last
}

/// Preserve the full comparison for recursive or ambiguous inputs.
fn check_all<'a>(
    mut checker: Checker<'a>,
    new_checker: impl Fn() -> Checker<'a>,
) -> TypecheckOutput {
    checker.run();
    let is_deciding = checker.text_types.is_deciding;
    let first = checker.finish();
    if !is_deciding || first.is_stopped {
        return first;
    }

    let mut silent = new_checker();
    silent.text_types.is_silent = true;
    silent.run();
    let known = silent.types_of_uses();
    if known.names.is_empty() && known.params.is_empty() {
        return first;
    }

    let mut checker = new_checker();
    checker.text_types.known = known;
    checker.run();
    let last = checker.finish();
    // A value that only a text uses can miss its type in the silent check. So the last check
    // can have more errors than the first one, but not when it is right.
    let errors =
        |output: &TypecheckOutput| output.diagnostics.iter().filter(|d| is_error(d)).count();
    if errors(&last) <= errors(&first) {
        last
    } else {
        first
    }
}

impl Checker<'_> {
    /// The type that `f"{expr}"` expects, for an `expr` with these open names: a `String`,
    /// unless one of them has no type for a known reason. An error is one. Another one is a
    /// parameter of a closure that has no type yet: the call with the closure can give it
    /// one.
    pub(super) fn expected_in_text(
        &mut self,
        open_names: &BTreeSet<String>,
        locals: &BTreeMap<String, String>,
    ) -> Option<&'static str> {
        let says_nothing = open_names.iter().any(|name| {
            let is_open = locals.get(name).is_some_and(|ty| ty == "<?>");
            is_open && (self.text_types.is_silent || self.open_names.has_reason(name))
        });
        if self.text_types.is_silent {
            let names = open_names.iter().cloned();
            self.open_names.shown.extend(names);
        }
        (!says_nothing).then_some("String")
    }

    /// `v.len()` and `match v { .. }` need the type of `v` at once. When no use before them
    /// says it, a text that showed `v` does.
    pub(super) fn use_shown_name(
        &mut self,
        expr: &ir::Expr,
        locals: &mut BTreeMap<String, String>,
    ) {
        if self.text_types.is_silent {
            if let ir::ExprKind::Var(name) = &expr.kind {
                let is_open = locals.get(name).is_some_and(|ty| ty == "<?>");
                if is_open
                    && self.open_names.shown.contains(name)
                    && !self.open_names.has_reason(name)
                {
                    locals.insert(name.clone(), "String".to_string());
                }
            }
        }
    }

    /// Remembers whether a text said the type of one of the names, which were open before.
    pub(super) fn note_text_types(
        &mut self,
        open_names: &BTreeSet<String>,
        locals: &BTreeMap<String, String>,
    ) {
        let is_closed = |name: &String| {
            let ty = locals.get(name);
            ty.is_some_and(|ty| !contains_unresolved_type(ty))
        };
        if open_names.iter().any(is_closed) {
            self.text_types.is_deciding = true;
            self.text_types.note_open_binding(self.current_symbol);
        }
    }

    /// The type of the new local `name` at `start`, with what its uses say about the holes
    /// in `ty`.
    pub(super) fn type_from_uses(&mut self, start: usize, name: &str, ty: String) -> String {
        if !contains_unresolved_type(&ty) {
            return ty;
        }
        self.text_types.note_open_binding(self.current_symbol);
        if self.text_types.known.names.is_empty() {
            return ty;
        }
        let binding = (self.current_symbol, start, name.to_string());
        match self.text_types.known.names.get(&binding) {
            Some(known) if self.types_compatible(known, &ty) => {
                self.merge_compatible_types(&ty, known)
            }
            _ => ty,
        }
    }

    /// The same for the parameter `index` of `function`.
    pub(super) fn parameter_type_from_uses(
        &mut self,
        function: ir::SymbolId,
        index: usize,
        ty: String,
    ) -> String {
        if !contains_unresolved_type(&ty) {
            return ty;
        }
        let known = &self.text_types.known.params;
        match known.get(&(function, index)).cloned() {
            Some(known) if self.types_compatible(&known, &ty) => {
                self.observe_fn_param_hole(Some(function), index, &known);
                self.merge_compatible_types(&ty, &known)
            }
            _ => ty,
        }
    }

    /// Remembers the type that the uses of the local `name` at `start` say.
    pub(super) fn note_type_of_uses(&mut self, start: usize, name: &str, ty: &str) {
        if self.text_types.is_silent && !contains_unresolved_type(ty) {
            let binding = (self.current_symbol, start, name.to_string());
            self.text_types.found.names.insert(binding, ty.to_string());
        }
    }

    /// The same for the names of the pattern of `arm`, with their types in `scope`.
    pub(super) fn note_types_of_arm(
        &mut self,
        arm: &ir::MatchArm,
        scope: &BTreeMap<String, String>,
    ) {
        if !self.text_types.is_silent {
            return;
        }
        let mut names = BTreeSet::new();
        collect_pattern_bindings(&arm.pattern, &mut names);
        for name in names {
            if let Some(ty) = scope.get(&name) {
                self.note_type_of_uses(arm.pattern.span.start, &name, ty);
            }
        }
    }

    /// What the uses of all names say, after a check with silent texts.
    fn types_of_uses(&mut self) -> TypesOfUses {
        let params = std::mem::take(&mut self.fn_param_inferred).into_iter();
        TypesOfUses {
            params: params
                .filter(|(_, ty)| !contains_unresolved_type(ty))
                .collect(),
            ..std::mem::take(&mut self.text_types.found)
        }
    }
}

/// The local names in `expr` whose type has a hole.
pub(super) fn open_names_in(
    expr: &ir::Expr,
    locals: &BTreeMap<String, String>,
) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    crate::ownership::visit_expr(expr, &mut |expr| {
        if let ir::ExprKind::Var(name) = &expr.kind {
            if locals
                .get(name)
                .is_some_and(|ty| contains_unresolved_type(ty))
            {
                names.insert(name.clone());
            }
        }
    });
    names
}
