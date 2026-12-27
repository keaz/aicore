//! Finds the types of values that a text shows before another use says what they are.
//!
//! `f"{v}"` shows a value of each type. An open `v` becomes a `String` there, which is
//! right when nothing else says its type. In `let v = make(); let s = f"{v}"; half(v)` the
//! later use says that it is a `Float`. So a program in which a text decides a type is
//! checked again: once with texts that say nothing, which finds the types that the other
//! uses say, and once with these types from the start.

use super::*;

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
    /// Whether texts say nothing, to find what the other uses say.
    is_silent: bool,
    found: TypesOfUses,
    pub(super) known: TypesOfUses,
}

/// Runs the check that `new_checker` starts, and the ones after it when a text decides.
pub(super) fn check<'a>(new_checker: impl Fn() -> Checker<'a>) -> TypecheckOutput {
    let mut checker = new_checker();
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
        self.text_types.is_deciding |= open_names.iter().any(is_closed);
    }

    /// The type of the new local `name` at `start`, with what its uses say about the holes
    /// in `ty`.
    pub(super) fn type_from_uses(&self, start: usize, name: &str, ty: String) -> String {
        if self.text_types.known.names.is_empty() || !contains_unresolved_type(&ty) {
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
    fn types_of_uses(self) -> TypesOfUses {
        let params = self.fn_param_inferred.into_iter();
        TypesOfUses {
            params: params
                .filter(|(_, ty)| !contains_unresolved_type(ty))
                .collect(),
            ..self.text_types.found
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
