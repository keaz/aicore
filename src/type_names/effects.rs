//! The effects of a program: which one a name in `effects { .. }` or
//! `capabilities { .. }` stands for.
//!
//! A name of the language always wins, so a program cannot declare `net`. A
//! declared effect is found in the own module and in the modules that it
//! imports, never in another one: a new `effect db;` somewhere else must not
//! change what `db` means here.
//!
//! The clauses of the checked program have one name for each effect, `db`, or a
//! name from [`separate_name`] when several modules declare a `db`. A name that
//! stands for nothing is reported and left out.

use super::*;
use crate::diagnostics::{Confidence, SuggestedFix};
use crate::effects::{is_control_effect, CHANGE, KNOWN_CAPABILITIES, KNOWN_EFFECTS};

/// The two clauses that name effects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Clause {
    Effects,
    Capabilities,
}

impl Clause {
    fn noun(self) -> &'static str {
        match self {
            Clause::Effects => "effect",
            Clause::Capabilities => "capability",
        }
    }

    fn unknown(self) -> &'static str {
        match self {
            Clause::Effects => "E2003",
            Clause::Capabilities => "E2007",
        }
    }

    fn duplicate(self) -> &'static str {
        match self {
            Clause::Effects => "E2004",
            Clause::Capabilities => "E2008",
        }
    }

    fn of_language(self) -> &'static [&'static str] {
        match self {
            Clause::Effects => KNOWN_EFFECTS,
            Clause::Capabilities => KNOWN_CAPABILITIES,
        }
    }

    fn known_names(self) -> String {
        let names = self.of_language().join(", ");
        match self {
            Clause::Effects => format!("known effects: {names}"),
            Clause::Capabilities => format!("known capabilities: {names}"),
        }
    }
}

/// Who can call a function, so who has to name its effects. Also who can use a
/// field or a variant, and has to write its type.
#[derive(Clone)]
pub(super) struct Callers {
    pub(super) visibility: ast::Visibility,
    /// The name of the function, the field or the variant in a message.
    pub(super) name: String,
}

/// Where the name of an effect stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// In the `effects` of a function.
    Function,
    /// In a `Fn` type.
    Type,
}

/// An effect that the program declares.
struct Found {
    name: String,
    module: String,
    visibility: ast::Visibility,
    /// Its name in the checked program.
    checked: String,
}

impl Found {
    fn new(name: &str, declaration: &Declaration) -> Self {
        let checked = declaration.renamed.clone();
        Self {
            name: name.to_string(),
            module: declaration.module.clone(),
            visibility: declaration.visibility,
            checked: checked.unwrap_or_else(|| name.to_string()),
        }
    }
}

impl Names<'_> {
    /// Checks `effect db;` of the current module.
    pub(super) fn effect_declaration(&mut self, def: &mut ast::EffectDef) {
        if KNOWN_EFFECTS.contains(&def.name.as_str()) {
            let name = &def.name;
            let message =
                format!("'{name}' is an effect of the language, so a program cannot declare it");
            let help = match name.as_str() {
                CHANGE => {
                    "give the effect another name; `change` is for the types of closures that change what they captured".to_string()
                }
                _ => format!(
                    "write `effects {{ {name} }}` without a declaration, or give the effect another name"
                ),
            };
            self.report("E2022", message, def.span, Some(help));
        }
        self.declared(&mut def.name, Group::Effects);
    }

    /// Reports the wrong names in an item of `std`. All other items get new ones.
    pub(super) fn effects_of_std(&mut self, item: &ast::Item) {
        for func in item.functions() {
            self.enter_effect_variables(func);
            let is_language = |names: &[String], clause: Clause| {
                (names.iter().enumerate()).all(|(index, name)| {
                    let is_known = clause.of_language().contains(&name.as_str()) && name != CHANGE
                        || func.effect_variables.iter().any(|it| it.name == *name);
                    is_known && !names[..index].contains(name)
                })
            };
            if !is_language(&func.effects, Clause::Effects)
                || !is_language(&func.capabilities, Clause::Capabilities)
            {
                self.effect_clause(&func.effects, Clause::Effects, func.span, None);
                let names = &func.capabilities;
                self.effect_clause(names, Clause::Capabilities, func.span, None);
            }
            self.effect_variables.clear();
        }
    }

    /// Goes into `func`, and reports the effect variables of it that no call can
    /// fill (`E2020`).
    pub(super) fn enter_effect_variables(&mut self, func: &ast::Function) {
        self.effect_variables.clear();
        for variable in &func.effect_variables {
            let name = &variable.name;
            let of_params = func.params.iter().map(|param| &param.ty);
            let of_bounds = func.generics.iter().flat_map(|it| &it.items);
            let of_bounds = of_bounds.flat_map(|it| &it.equal).map(|it| &it.ty);
            if !of_params.chain(of_bounds).any(|ty| names_effect(ty, name)) {
                let message = format!(
                    "the effect variable '{name}' is in no parameter type, so no call can say what it is"
                );
                let help = format!(
                    "use it in the type of a parameter (`f: Fn() -> Int effects {{ {name} }}`), or remove it"
                );
                self.report("E2020", message, variable.span, Some(help));
            }
            self.effect_variables.push(name.clone());
        }
    }

    /// Replaces the names of the effects in a `Fn` type. Wrong ones go away.
    pub(super) fn effects_of_type(&mut self, effects: &mut Vec<ast::EffectName>) {
        let users = self.type_users.clone();
        let mut checked: Vec<ast::EffectName> = Vec::new();
        for effect in effects.iter() {
            let (name, span) = (&effect.name, effect.span);
            let place = Place::Type;
            let Some(name) = self.checked_effect(name, Clause::Effects, span, &users, place) else {
                continue;
            };
            if checked.iter().any(|it| it.name == name) {
                let message = format!("duplicate effect '{}' in this type", effect.name);
                self.report("E2004", message, span, None);
                continue;
            }
            checked.push(ast::EffectName { name, span });
        }
        let is_same = checked.len() == effects.len()
            && (checked.iter().zip(effects.iter())).all(|(new, old)| new.name == old.name);
        if !is_same {
            self.has_paths = true;
            *effects = checked;
        }
    }

    /// The name of an effect in the checked program. `users` can see the place.
    fn checked_effect(
        &mut self,
        name: &str,
        clause: Clause,
        span: Span,
        users: &Option<Callers>,
        place: Place,
    ) -> Option<String> {
        if self.effect_variables.iter().any(|it| it == name) {
            if clause == Clause::Effects {
                return Some(name.to_string());
            }
            let message = format!("the effect variable '{name}' cannot be a capability");
            let help = format!(
                "remove it from `capabilities {{ .. }}`; the function that makes the value for the parameter has the capability"
            );
            self.report("E2019", message, span, Some(help));
            return None;
        }
        if (name, clause, place) == (CHANGE, Clause::Effects, Place::Function) {
            let message = "a function does not declare the effect 'change'";
            let help = "remove it: the parameters show what a function changes, such as `stock: RefMut[Map[String, Int]]`; only the type of a function value has this effect";
            self.report("E1379", message.to_string(), span, Some(help.to_string()));
            return None;
        }
        if clause.of_language().contains(&name) {
            return Some(name.to_string());
        }
        let found = self.effect(name, clause, span)?;
        if let Some(users) = users {
            self.check_callers(&found, users, span, place);
        }
        Some(found.checked)
    }

    /// Replaces the names in the clauses of `func` by the ones of the checked
    /// program. `callers` says who can call the function.
    pub(super) fn effect_clauses(&mut self, func: &mut ast::Function, callers: Option<Callers>) {
        let effects = self.effect_clause(&func.effects, Clause::Effects, func.span, callers);
        let capabilities = &func.capabilities;
        let capabilities = self.effect_clause(capabilities, Clause::Capabilities, func.span, None);
        for (names, checked) in [
            (&mut func.effects, effects),
            (&mut func.capabilities, capabilities),
        ] {
            if *names != checked {
                self.has_paths = true;
                *names = checked;
            }
        }
    }

    fn effect_clause(
        &mut self,
        names: &[String],
        clause: Clause,
        span: Span,
        callers: Option<Callers>,
    ) -> Vec<String> {
        let mut checked: Vec<String> = Vec::new();
        for name in names {
            let place = Place::Function;
            let Some(new) = self.checked_effect(name, clause, span, &callers, place) else {
                continue;
            };
            if checked.contains(&new) {
                let message = format!("duplicate {} '{new}' in signature", clause.noun());
                self.report(clause.duplicate(), message, span, None);
                continue;
            }
            checked.push(new);
        }
        checked
    }

    /// The name of an effect is often wrong in both clauses. One message is
    /// enough then.
    fn report_once(&mut self, diagnostic: Diagnostic) {
        if !self.diagnostics.contains(&diagnostic) {
            self.diagnostics.push(diagnostic);
        }
    }

    fn report(&mut self, code: &str, message: String, span: Span, help: Option<String>) {
        let file = self.file_of(&self.current);
        let diagnostic = Diagnostic::error(code, message, file, span);
        self.report_once(match help {
            Some(help) => diagnostic.with_help(help),
            None => diagnostic,
        });
    }

    /// The declared effect that `name` stands for in the current module. `None`
    /// after an error that leaves it open.
    fn effect(&mut self, name: &str, clause: Clause, span: Span) -> Option<Found> {
        if let Some((path, name)) = name.rsplit_once('.') {
            return self.effect_in(path, name, clause, span);
        }
        let as_found = |found: Vec<&Declaration>| -> Vec<Found> {
            found.into_iter().map(|it| Found::new(name, it)).collect()
        };
        match self.seen(name, Group::Effects, false) {
            Seen::Own(own) => Some(Found::new(name, own[0])),
            Seen::Imported(imported) => {
                let found = as_found(imported);
                if found.len() > 1 {
                    let modules: Vec<_> = found.iter().map(|it| it.module.clone()).collect();
                    let file = self.file_of(&self.current);
                    self.report_once(ambiguous_name("effect", name, &modules, None, file, span));
                }
                found.into_iter().next()
            }
            Seen::Elsewhere(others) => {
                let found = as_found(others);
                self.report_missing_import(&found, span);
                found.into_iter().next()
            }
            Seen::Nothing => {
                let hidden = self.declared_effects(name).next();
                let hidden = hidden.map(|it| Found::new(name, it));
                match &hidden {
                    Some(hidden) => self.report_hidden_effect(hidden, span),
                    None => self.report_unknown_effect(name, clause, span),
                }
                hidden
            }
        }
    }

    /// Like [`Names::effect`] for `path.name`.
    fn effect_in(&mut self, path: &str, name: &str, clause: Clause, span: Span) -> Option<Found> {
        let modules = self.modules_named(path);
        let found: Vec<Found> = (self.declared_effects(name))
            .filter(|it| modules.contains(&it.module))
            .map(|it| Found::new(name, it))
            .collect();
        if modules.is_empty() {
            let ends_with_path =
                |module: &str| module == path || module.ends_with(&format!(".{path}"));
            let others: Vec<Found> = (self.declared_effects(name))
                .filter(|it| ends_with_path(&it.module) && self.is_accessible(it))
                .map(|it| Found::new(name, it))
                .collect();
            if others.is_empty() {
                let message = format!("module qualifier '{path}' is not imported");
                let help = "add an explicit import for that module".to_string();
                self.report("E2102", message, span, Some(help));
            } else {
                self.report_missing_import(&others, span);
            }
            return others.into_iter().next();
        }
        if modules.len() > 1 && !found.is_empty() {
            let declaring: Vec<_> = found.iter().map(|it| &it.module).collect();
            let file = self.file_of(&self.current);
            self.report_once(ambiguous_path(path, name, &modules, &declaring, file, span));
        }
        let Some(first) = found.into_iter().next() else {
            let module = &modules[0];
            let message = format!("module '{module}' has no effect '{name}'");
            let help = (KNOWN_EFFECTS.contains(&name))
                .then(|| format!("`{name}` is an effect of the language; write `{name}`"));
            self.report(clause.unknown(), message, span, help);
            return None;
        };
        let is_visible = first.module == self.current
            || (self.declared_effects(name))
                .any(|it| it.module == first.module && self.is_accessible(it));
        if !is_visible {
            self.report_hidden_effect(&first, span);
        }
        Some(first)
    }

    /// Every `effect name;` of the program, in the order of the program.
    fn declared_effects<'n>(&'n self, name: &str) -> impl Iterator<Item = &'n Declaration> {
        let found = self.declarations.get(name).into_iter().flatten();
        found.filter(|it| it.group == Group::Effects)
    }

    /// The names that the current module can write for a declared effect: `db`,
    /// or a path when `db` is ambiguous.
    fn visible_effects(&self) -> Vec<String> {
        let mut visible = Vec::new();
        for name in self.declarations.keys() {
            match self.seen(name, Group::Effects, false) {
                Seen::Own(_) => visible.push(name.clone()),
                Seen::Imported(found) if found.len() == 1 => visible.push(name.clone()),
                Seen::Imported(found) => {
                    visible.extend(found.iter().map(|it| format!("{}.{name}", it.module)));
                }
                Seen::Elsewhere(_) | Seen::Nothing => {}
            }
        }
        visible.retain(|name| !KNOWN_EFFECTS.contains(&name.as_str()));
        visible
    }

    fn report_unknown_effect(&mut self, name: &str, clause: Clause, span: Span) {
        let visible = self.visible_effects();
        let message = format!("unknown {} '{name}'", clause.noun());
        let mut diagnostic =
            Diagnostic::error(clause.unknown(), message, self.file_of(&self.current), span)
                .with_help(clause.known_names());
        if !visible.is_empty() {
            let names = visible.join(", ");
            diagnostic = diagnostic.with_help(format!("declared effects: {names}"));
        }
        let candidates = clause.of_language().iter().copied();
        let candidates = candidates.chain(visible.iter().map(String::as_str));
        if clause == Clause::Capabilities && is_control_effect(name) {
            diagnostic = diagnostic.with_help(format!(
                "the `{name}` effect needs no capability; remove it from `capabilities {{ ... }}`"
            ));
        } else if let Some(suggestion) = crate::suggest::closest_name(name, candidates) {
            diagnostic = diagnostic.with_help(format!("did you mean '{suggestion}'?"));
        } else {
            diagnostic = diagnostic.with_help(format!(
                "write `effect {name};` at the top of the file to declare an effect of your own"
            ));
        }
        self.report_once(diagnostic);
    }

    /// `E2102` for an effect of a module that the current one does not import.
    fn report_missing_import(&mut self, found: &[Found], span: Span) {
        let Some(first) = found.first() else {
            return;
        };
        let modules: Vec<_> = found.iter().map(|it| format!("'{}'", it.module)).collect();
        let imports: Vec<_> = (found.iter())
            .map(|it| format!("`import {};`", it.module))
            .collect();
        let plural = if found.len() == 1 { "" } else { "s" };
        let message = format!(
            "effect '{}' belongs to the module{plural} {}, which this module does not import",
            first.name,
            joined(&modules, "and")
        );
        let file = self.file_of(&self.current);
        let mut diagnostic = Diagnostic::error("E2102", message, file, span)
            .with_help(format!("add {}", joined(&imports, "or")));
        if let ([only], Some(sources)) = (found, self.sources) {
            if let Some(source) = crate::package_loader::source_text(sources, file) {
                let fix = crate::import_fix::import_fix(&source, &only.module);
                diagnostic = diagnostic.with_fix(fix);
            }
        }
        self.report_once(diagnostic);
    }

    /// `E2102` for an effect that is private in another module, or `pub(crate)`
    /// in another package.
    fn report_hidden_effect(&mut self, found: &Found, span: Span) {
        let item = format!("{}.{}", found.module, found.name);
        let package = |module: &str| {
            let package = self.modules.packages.get(module);
            package.map_or("<unknown>", String::as_str)
        };
        let (message, help) = if found.visibility == ast::Visibility::Crate {
            let (owner, current) = (package(&found.module), package(&self.current));
            (
                format!(
                    "effect '{item}' is `pub(crate)` in package '{owner}' and not accessible from package '{current}'"
                ),
                format!(
                    "`pub(crate)` items are visible only inside their own package; mark '{item}' as `pub` to use it from package '{current}'"
                ),
            )
        } else {
            (
                format!("effect '{item}' is private and not accessible from this module"),
                format!(
                    "write `pub effect {};` in module '{}'",
                    found.name, found.module
                ),
            )
        };
        self.report("E2102", message, span, Some(help));
    }

    /// `E2023`: every caller has to write the effects of a function, so whoever
    /// can call it must be able to name them.
    /// The same holds for the effects in the type of a field that others can use.
    fn check_callers(&mut self, effect: &Found, callers: &Callers, span: Span, place: Place) {
        use ast::Visibility::*;
        let (hidden, outside) = match (effect.visibility, callers.visibility) {
            (Private, Public | Crate) => ("private", "module"),
            (Crate, Public) => ("`pub(crate)`", "package"),
            _ => return,
        };
        let Found { name, module, .. } = effect;
        let declared = (self.declared_effects(name)).find(|it| it.module == *module);
        let is_own = *module == self.current;
        let Some(declared) = declared.filter(|it| is_own || self.is_accessible(it)) else {
            return; // `E2102` says so.
        };
        let start = declared.start;
        let prefix = match callers.visibility {
            Crate => "pub(crate)",
            _ => "pub",
        };
        let user = &callers.name;
        let message = match place {
            Place::Function => format!(
                "'{user}' is `{prefix}`, but its effect '{name}' is {hidden}, so a caller in another {outside} cannot declare that effect"
            ),
            Place::Type => format!(
                "'{user}' is `{prefix}`, but the effect '{name}' in its type is {hidden}, so another {outside} cannot write that type"
            ),
        };
        let help = match is_own {
            true => format!("write `{prefix} effect {name};`"),
            false => format!("write `{prefix} effect {name};` in module '{module}'"),
        };
        let file = self.file_of(&self.current);
        let mut diagnostic = Diagnostic::error("E2023", message, file, span).with_help(help);
        if is_own && effect.visibility == Private {
            diagnostic = diagnostic.with_fix(SuggestedFix {
                message: format!("make the effect '{name}' `{prefix}`"),
                replacement: Some(format!("{prefix} ")),
                start: Some(start),
                end: Some(start),
                confidence: Confidence::Certain,
            });
        }
        self.report_once(diagnostic);
    }
}

/// Whether an effect in `ty` is `name`.
fn names_effect(ty: &ast::TypeExpr, name: &str) -> bool {
    match &ty.kind {
        ast::TypeKind::Named { args, .. } => args.iter().any(|arg| names_effect(arg, name)),
        ast::TypeKind::WithEffects { result, effects } => {
            effects.iter().any(|it| it.name == name) || names_effect(result, name)
        }
        ast::TypeKind::DynTrait { .. } | ast::TypeKind::Unit | ast::TypeKind::Hole => false,
    }
}
