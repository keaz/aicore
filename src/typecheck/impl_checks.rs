//! Errors in the heads of `impl` blocks: a type parameter that is not declared or
//! that says nothing (`E1352`), two blocks for one type (`E1351`), and an `impl` for
//! all types where a trait of the language does not allow it (`E1353`).

use super::impl_match::ImplHead;
use super::*;
use crate::ast;

/// The word that a block starts with.
const IMPL: &str = "impl";

impl Checker<'_> {
    /// The type parameters of an `impl` as the program writes them:
    /// `[T: Shape + Named, U]`. `more` are others that it should have.
    fn shown_params(&self, def: &ir::ImplDef, more: &[String]) -> String {
        let text = |ty: &ir::TypeId| self.type_text(*ty);
        let known = def.generics.iter();
        let known =
            known.map(|it| ast::type_parameter_text(&it.name, &it.bounds, &it.items, &text));
        let all: Vec<_> = known.chain(more.iter().cloned()).collect();
        format!("[{}]", all.join(", "))
    }

    /// Reports `E1352` for the type parameters of the `impl` with the index `item`,
    /// and returns the names that it should declare. They are in scope then, so
    /// nothing else reports them.
    pub(super) fn check_impl_params(&mut self, item: usize, def: &ir::ImplDef) -> Vec<String> {
        let types = def.trait_args.iter().chain(&def.target);
        let types = types.filter_map(|ty| self.types.get(ty));
        let is_param = |name: &&str| {
            let mut of_methods = def.methods.iter().flat_map(|method| &method.generics);
            let is_known = self.type_params_in_scope.contains(*name) || self.is_declared_type(name);
            !is_known
                && (is_symbolic_generic_name(name) || of_methods.any(|param| param.name == **name))
        };
        let is_in_name = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '.';
        let names = types.flat_map(|ty| ty.split(|ch| !is_in_name(ch)));
        let names = names.filter(|name| !name.is_empty()).filter(is_param);
        let mut missing: Vec<String> = Vec::new();
        for name in names {
            if !missing.iter().any(|known| known == name) {
                missing.push(name.to_string());
            }
        }
        if !missing.is_empty() {
            self.report_undeclared_params(def, &missing);
            self.type_params_in_scope.extend(missing.iter().cloned());
        }
        let named = self.impl_table.head(item).map(ImplHead::named_params);
        for (index, param) in def.generics.iter().enumerate() {
            let is_named = named.as_ref().is_none_or(|named| named.contains(&index));
            let shown = self.impl_shown(def);
            // The error about an unknown type in the head is there already.
            if is_named || contains_unresolved_type(&shown) {
                continue;
            }
            let name = &param.name;
            let help = match def.is_inherent && !shown.contains('[') {
                true => format!("write the type with its type arguments, such as `impl[{name}] {shown}[{name}]`"),
                false => format!(
                    "use '{name}' in `{shown}`, or declare it at the methods that need it"
                ),
            };
            self.diagnostics.push(
                Diagnostic::error(
                    "E1352",
                    format!("nothing says what the type parameter '{name}' of the `impl` is: '{shown}' does not name it"),
                    self.file,
                    def.span,
                )
                .with_help(help),
            );
        }
        missing
    }

    fn report_undeclared_params(&mut self, def: &ir::ImplDef, missing: &[String]) {
        let shown = self.impl_shown(def);
        let names: Vec<_> = missing.iter().map(|name| format!("'{name}'")).collect();
        let (parameters, them) = match missing.len() {
            1 => ("type parameter", "it"),
            _ => ("type parameters", "them"),
        };
        let all = self.shown_params(def, missing);
        let mut error = Diagnostic::error(
            "E1352",
            format!(
                "the `impl` of '{shown}' does not declare the {parameters} {}",
                names.join(", ")
            ),
            self.file,
            def.span,
        )
        .with_help(format!(
            "write `impl{all} {shown}`; the methods have {them} then, and do not declare {them} again"
        ));
        if def.generics.is_empty() {
            let end = def.span.start + IMPL.len();
            error = error.with_fix(SuggestedFix {
                message: format!("declare the {parameters} of the `impl`"),
                replacement: Some(format!("[{}]", missing.join(", "))),
                start: Some(end),
                end: Some(end),
                confidence: Confidence::Certain,
            });
        }
        self.diagnostics.push(error);
    }

    /// Whether the current module can mean a type of the program or of the language
    /// by `name`.
    fn is_declared_type(&self, name: &str) -> bool {
        self.type_aliases.contains_key(name)
            || self.visible_struct_info(name).is_some()
            || self.visible_enum_info(name).is_some()
            || preflight_builtin_type_known(canonical_builtin_type_name(name))
    }

    /// The head of the `impl` as the program writes it.
    fn impl_shown(&self, def: &ir::ImplDef) -> String {
        let text = |ty: &ir::TypeId| self.types.get(ty).cloned().unwrap_or_default();
        if let Some(target) = def.target.as_ref().filter(|_| def.is_inherent) {
            return text(target);
        }
        let args: Vec<_> = def.trait_args.iter().map(text).collect();
        format!("{}[{}]", def.trait_name, args.join(", "))
    }

    /// How `ty` gets the trait `name`, which it does not have.
    pub(super) fn how_to_satisfy(&self, name: &str, ty: &str) -> String {
        self.help_for_unmet_impl(name, ty).unwrap_or_else(|| {
            let own = self.impl_to_write(name, &[ty.to_string()]);
            format!("add {own}, or use a type that implements '{name}'")
        })
    }

    /// What is missing for `ty` to have the trait `name` by a block with type
    /// parameters. `None` when no such block has a head for it.
    pub(super) fn help_for_unmet_impl(&self, name: &str, ty: &str) -> Option<String> {
        let (header, mut bound, mut of) = self.unmet_impl(name, ty)?;
        // The bound can miss for the same reason.
        let mut seen = BTreeSet::from([(name.to_string(), ty.to_string())]);
        while seen.insert((bound.clone(), of.clone())) {
            let Some((_, next, next_of)) = self.unmet_impl(&bound, &of) else {
                break;
            };
            (bound, of) = (next, next_of);
        }
        let what = if self.is_type_param(&of) {
            self.bound_to_add(&of, &bound)
        } else if let Some(reason) = self.missing_trait_help(&bound, &of) {
            reason
        } else {
            format!(
                "add {}",
                self.impl_to_write(&bound, std::slice::from_ref(&of))
            )
        };
        let mut help = format!("`{header}` is for '{ty}' when '{of}' has `{bound}`: {what}");
        // An `impl` cannot be for a type parameter of a function.
        if !self.contains_type_variable(ty) {
            let own = self.impl_to_write(name, &[ty.to_string()]);
            help.push_str(&format!("; or write {own}"));
        }
        Some(help)
    }

    /// The `impl` that gives `args` the trait `name`, without its methods.
    pub(super) fn impl_to_write(&self, name: &str, args: &[String]) -> String {
        let info = self.lookup_trait_info(name).map(|(_, info)| info);
        let has_all = info.is_some_and(|info| info.methods.values().all(|it| it.has_default));
        let end = if has_all { ";" } else { " { .. }" };
        format!("`impl {name}[{}]{end}`", args.join(", "))
    }

    /// The header of an `impl` of the trait `name` whose head is for `ty`, with the
    /// first bound that does not hold and the type that misses it.
    fn unmet_impl(&self, name: &str, ty: &str) -> Option<(String, String, String)> {
        self.impl_table.of_trait(name).find_map(|head| {
            let (of, bound) = self.missing_bound_of_impl(head.item, ty)??;
            let Some(ir::Item::Impl(def)) = self.program.items.get(head.item) else {
                return None;
            };
            let params = self.shown_params(def, &[]);
            let items = def.generics.iter().flat_map(|it| &it.items);
            let clause = ast::where_clause(items, &|ty| self.type_text(*ty));
            let header = format!("impl{params} {}{clause}", self.impl_shown(def));
            Some((header, bound, of))
        })
    }

    /// Reports `E1351` for each earlier `impl` that is for a type of the `impl` with
    /// the index `item` too.
    pub(super) fn report_overlaps(&mut self, item: usize, def: &ir::ImplDef) {
        let overlaps: Vec<_> = (self.overlaps.iter())
            .filter(|overlap| overlap.second == item)
            .cloned()
            .collect();
        for overlap in overlaps {
            let Some(ir::Item::Impl(first)) = self.program.items.get(overlap.first) else {
                continue;
            };
            // `E1353` says more about a `Drop` for all types.
            if self.is_core_for_all_types(overlap.first) || self.is_core_for_all_types(item) {
                continue;
            }
            let file = self.file_of_item(overlap.first);
            if def.is_inherent {
                self.report_shared_methods(first, &file, def, &overlap.types);
                continue;
            }
            // The same text twice is `E1105`.
            let is_repeated = first.generics.is_empty()
                && def.generics.is_empty()
                && first.trait_args == def.trait_args;
            if is_repeated {
                continue;
            }
            let shown = format!("{}[{}]", def.trait_name, overlap.types);
            let message = format!("two `impl` blocks are for '{shown}'");
            let is_of_effects = [first, def]
                .iter()
                .any(|def| crate::fn_effects::has_effects(&self.impl_shown(def)));
            self.push_overlap(message, def.span, &file, first.span, "the other `impl`");
            if is_of_effects {
                self.help_last_error(
                    "function types that differ only in their effects are one type for an `impl`",
                );
            }
        }
    }

    /// `E1351` for the methods that both inherent `impl` blocks have.
    fn report_shared_methods(
        &mut self,
        first: &ir::ImplDef,
        file: &str,
        second: &ir::ImplDef,
        types: &str,
    ) {
        let is_name = |def: &ir::ImplDef| {
            let target = def.target.and_then(|ty| self.types.get(&ty));
            target.is_none_or(|target| extract_generic_args(target).is_none())
        };
        // Two methods with one name of `impl Stack` are `E1100`.
        if is_name(first) && is_name(second) {
            return;
        }
        for method in &second.methods {
            let name = method_name_key(&method.name);
            let other = (first.methods.iter()).find(|it| method_name_key(&it.name) == name);
            if let Some(other) = other {
                let message = format!("two `impl` blocks have a method '{name}' for '{types}'");
                self.push_overlap(message, method.span, file, other.span, "the other method");
            }
        }
    }

    fn push_overlap(
        &mut self,
        message: String,
        span: crate::span::Span,
        other_file: &str,
        other: crate::span::Span,
        label: &str,
    ) {
        let mut error = Diagnostic::error("E1351", message, self.file, span).with_help(
            "no `impl` goes before another one: remove one of the two, or change a head or a bound so that no type fits both",
        );
        error.spans.push(DiagnosticSpan {
            file: other_file.to_string(),
            start: other.start,
            end: other.end,
            label: Some(label.to_string()),
            ..DiagnosticSpan::default()
        });
        self.diagnostics.push(error);
    }

    pub(super) fn file_of_item(&self, item: usize) -> String {
        let module = self.module_name_for_item(item);
        let file = self.module_files.and_then(|files| files.get(&module));
        file.map_or(self.entry_file, String::as_str).to_string()
    }

    /// Whether the `impl` is one of a trait of the language for all types.
    fn is_core_for_all_types(&self, item: usize) -> bool {
        let Some(ir::Item::Impl(def)) = self.program.items.get(item) else {
            return false;
        };
        let is_blanket = (self.impl_table.head(item)).is_some_and(ImplHead::is_blanket);
        !def.is_inherent && is_blanket && self.is_language_trait(&def.trait_name)
    }

    /// Whether the compiler itself calls the methods of the trait.
    fn is_language_trait(&self, name: &str) -> bool {
        Self::unqualified_name(name) == "Drop" || self.core_trait_of(name).is_some()
    }

    /// Reports `E1353` for an `impl` of a trait of the language that is for all
    /// types, or that ends some values of a type and not the others. Returns whether
    /// it did.
    pub(super) fn refuse_impl_for_all_types(&mut self, item: usize, def: &ir::ImplDef) -> bool {
        let core = self.core_trait_of(&def.trait_name);
        let is_drop = core.is_none();
        let Some(head) = self.impl_table.head(item) else {
            return false;
        };
        if !self.is_language_trait(&def.trait_name) {
            return false;
        }
        let error = if head.is_blanket() {
            let name = &def.trait_name;
            let why = match core {
                Some(_) => "would change what the operators and `f\"{x}\"` do for the types of the language",
                None => "would run for each value of the program",
            };
            Diagnostic::error(
                "E1353",
                format!("`{name}` cannot be implemented for all types: it {why}"),
                self.file,
                def.span,
            )
            .with_help(format!(
                "write one `impl {name}[..]` for each struct or enum that needs it"
            ))
        } else if let Some((param, bound, ty)) =
            is_drop.then(|| self.extra_drop_bound(def)).flatten()
        {
            Diagnostic::error(
                "E1353",
                format!(
                    "`drop` would run for some values of '{ty}' only: the declaration of '{ty}' has no bound '{param}: {bound}'"
                ),
                self.file,
                def.span,
            )
            .with_help(format!(
                "add the bound to the declaration of '{ty}' too, or remove it here"
            ))
        } else {
            return false;
        };
        self.diagnostics.push(error);
        true
    }

    /// A bound of an `impl Drop` that the declaration of its type does not have, with
    /// the type parameter and the name of the type.
    fn extra_drop_bound(&self, def: &ir::ImplDef) -> Option<(String, String, String)> {
        let target = self.normalize_type(self.types.get(def.trait_args.first()?)?);
        let name = base_type_name(&target);
        let args = extract_generic_args(&target).unwrap_or_default();
        let declared = match (self.core_struct(&target), self.core_enum(&target)) {
            (Some(info), _) => &info.generic_bounds,
            (None, Some(info)) => &info.generic_bounds,
            (None, None) => return None,
        };
        for param in &def.generics {
            let of_param = args
                .iter()
                .zip(declared)
                .filter(|(arg, _)| **arg == param.name);
            let known: Vec<_> = of_param.flat_map(|(_, bounds)| bounds.clone()).collect();
            let known = self.with_supertraits(&known);
            let extra = param.bounds.iter().find(|bound| !known.contains(bound));
            if let Some(bound) = extra {
                return Some((param.name.clone(), bound.clone(), name.to_string()));
            }
        }
        None
    }
}
