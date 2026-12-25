//! The capabilities that functions need (`E2009`), and the ones of an `impl` that its
//! trait does not have (`E1108`).
//!
//! `capabilities { fs }` means "may use the whole file system". A function needs the
//! clause when it uses a function that has it: it calls it, writes its name as a value,
//! does one of the two in a closure, or lets a value with such a `drop` method go. Who
//! calls a function value needs nothing, because who made the value had the right.
//!
//! An `extern` function and an intrinsic have no clause, so the effects of them count
//! for the caller. Only the functions of `std` may use an intrinsic without the clause:
//! `file_read_line` works on a file that somebody else opened, and says so by leaving
//! the clause out. `tests/capability_tests.rs` checks which functions of `std` have it.

use super::*;
use crate::ownership::{DropPoint, Ending};
use crate::span::Span;

/// For each function the capabilities that it needs, each with the way to the function
/// that has it.
pub type CapabilityUsage = BTreeMap<ir::SymbolId, BTreeMap<String, Vec<String>>>;

/// A place in a function that uses another function.
#[derive(Debug, Clone)]
pub(super) struct Use {
    span: Span,
    used: Used,
    way: Way,
    in_closure: bool,
}

#[derive(Debug, Clone)]
enum Used {
    Function(ir::SymbolId),
    /// A function that the checker knows without a declaration.
    Builtin(String),
}

#[derive(Debug, Clone)]
pub(super) enum Way {
    Call,
    /// The name of the function is a value.
    Value,
    /// The end of a value runs the function.
    Drop(Box<(Ending, String)>),
}

/// A function of the program, and where it is written.
struct Declaration<'a> {
    func: &'a ir::Function,
    module: String,
    role: Role<'a>,
}

#[derive(Clone, Copy, PartialEq)]
enum Role<'a> {
    Function,
    /// A method in a trait, by the name of the trait.
    InTrait(&'a str),
    /// A method in an `impl` of the trait, and the default body of a method.
    OfTrait(&'a str),
}

impl Declaration<'_> {
    fn is_std(&self) -> bool {
        is_std_module_name(&self.module)
    }

    fn is_inherited(&self) -> bool {
        self.func.default_method == ir::DefaultMethod::Inherited
    }

    /// The name in a call path.
    fn key(&self) -> String {
        match self.role {
            Role::InTrait(name) => format!("{name}::{}", self.func.name),
            _ => Checker::qualified_function_key(&self.module, &self.func.name),
        }
    }

    /// The capabilities that a use in `user` needs.
    fn needed_by(&self, user: &Declaration<'_>) -> Vec<&String> {
        let has_no_clause = self.func.is_extern || self.func.is_intrinsic;
        if !has_no_clause {
            return self.func.capabilities.iter().collect();
        }
        if self.func.is_intrinsic && user.is_std() {
            return Vec::new();
        }
        let effects = self.func.effects.iter();
        effects.filter(|effect| is_authority(effect)).collect()
    }
}

/// `panic` and `diverge` say how a function ends, and a variable says nothing by itself.
fn is_authority(effect: &str) -> bool {
    !crate::effects::is_control_effect(effect) && !crate::fn_effects::is_variable(effect)
}

/// What the functions of the program need.
struct Needs<'c, 'a> {
    declarations: BTreeMap<ir::SymbolId, Declaration<'a>>,
    /// The methods of the traits, by the names of the trait and the method.
    in_traits: BTreeMap<(&'a str, &'a str), ir::SymbolId>,
    uses: &'c BTreeMap<ir::SymbolId, Vec<Use>>,
    builtins: &'c BTreeMap<String, FnSig>,
    of_functions: BTreeMap<ir::SymbolId, Effects>,
}

impl<'c, 'a> Needs<'c, 'a> {
    fn find(
        declarations: BTreeMap<ir::SymbolId, Declaration<'a>>,
        uses: &'c BTreeMap<ir::SymbolId, Vec<Use>>,
        builtins: &'c BTreeMap<String, FnSig>,
    ) -> Self {
        let methods = declarations
            .iter()
            .filter_map(|(symbol, it)| match it.role {
                Role::InTrait(name) => Some(((name, it.func.name.as_str()), *symbol)),
                _ => None,
            });
        let mut needs = Needs {
            in_traits: methods.collect(),
            declarations,
            uses,
            builtins,
            of_functions: BTreeMap::new(),
        };
        for user in uses.keys() {
            let direct: Effects = needs
                .uses_in(*user)
                .flat_map(|it| needs.of_use(*user, it))
                .cloned()
                .collect();
            if !direct.is_empty() {
                needs.of_functions.insert(*user, direct);
            }
        }
        needs.add_what_callees_miss();
        needs
    }

    /// The uses that count for the function. An inherited method only calls the default
    /// body, which has an error of its own.
    fn uses_in(&self, user: ir::SymbolId) -> impl Iterator<Item = &'c Use> + '_ {
        let declaration = self.declarations.get(&user);
        let is_inherited = declaration.is_some_and(Declaration::is_inherited);
        let uses = self.uses.get(&user).into_iter().flatten();
        uses.filter(move |it| !is_inherited || matches!(it.way, Way::Drop(_)))
    }

    fn of_use(&self, user: ir::SymbolId, of: &'c Use) -> Vec<&String> {
        let Some(user) = self.declarations.get(&user) else {
            return Vec::new();
        };
        match &of.used {
            Used::Function(symbol) => {
                let used = self.declarations.get(symbol);
                used.map_or_else(Vec::new, |used| used.needed_by(user))
            }
            Used::Builtin(name) => {
                let used = self.builtins.get(name);
                used.map_or_else(Vec::new, |used| used.capabilities.iter().collect())
            }
        }
    }

    /// What the function needs and its clause does not have.
    fn missing(&self, symbol: ir::SymbolId) -> Effects {
        let needed = self.of_functions.get(&symbol);
        let declared = self.declarations.get(&symbol);
        let declared = declared.map(|it| it.func.capabilities.as_slice());
        let declared = declared.unwrap_or_default();
        let missing = needed.into_iter().flatten();
        missing
            .filter(|it| !declared.contains(it))
            .cloned()
            .collect()
    }

    /// A function that uses one without the clause that it needs will need the clause
    /// too, so all errors are there at once.
    fn add_what_callees_miss(&mut self) {
        let symbols: Vec<_> = self.of_functions.keys().copied().collect();
        let mut open: Vec<_> = symbols
            .into_iter()
            .filter(|symbol| !self.missing(*symbol).is_empty())
            .collect();
        if open.is_empty() {
            return;
        }
        let mut users: BTreeMap<ir::SymbolId, BTreeSet<ir::SymbolId>> = BTreeMap::new();
        for user in self.uses.keys() {
            for of in self.uses_in(*user) {
                if let Used::Function(symbol) = &of.used {
                    users.entry(*symbol).or_default().insert(*user);
                }
            }
        }
        while let Some(symbol) = open.pop() {
            let missing = self.missing(symbol);
            for user in users.get(&symbol).into_iter().flatten() {
                let before = self.missing(*user);
                let needed = self.of_functions.entry(*user).or_default();
                needed.extend(missing.iter().cloned());
                if self.missing(*user) != before {
                    open.push(*user);
                }
            }
        }
    }

    /// The shortest way from `start` to a function that has the capability, and the use
    /// in `start` that it begins with.
    fn way_to(&self, start: ir::SymbolId, capability: &String) -> Option<(Vec<String>, &'c Use)> {
        let name = self.declarations.get(&start)?.key();
        let mut queue = VecDeque::from([(start, vec![name], None)]);
        let mut visited = BTreeSet::from([start]);
        while let Some((user, names, first)) = queue.pop_front() {
            for of in self.uses_in(user) {
                let first = first.unwrap_or(of);
                let with = |name: String| names.iter().cloned().chain([name]).collect();
                let symbol = match &of.used {
                    Used::Function(symbol) => *symbol,
                    Used::Builtin(name) => {
                        if self.of_use(user, of).contains(&capability) {
                            return Some((with(name.clone()), first));
                        }
                        continue;
                    }
                };
                let Some(used) = self.declarations.get(&symbol) else {
                    continue;
                };
                if self.of_use(user, of).contains(&capability) {
                    return Some((with(used.key()), first));
                }
                if self.missing(symbol).contains(capability) && visited.insert(symbol) {
                    queue.push_back((symbol, with(used.key()), Some(first)));
                }
            }
        }
        None
    }

    /// The method in the trait for a method of an `impl` or a default body.
    fn method_in_trait(&self, of: &Declaration<'_>) -> Option<(ir::SymbolId, &Declaration<'a>)> {
        let Role::OfTrait(name) = of.role else {
            return None;
        };
        let symbol = self
            .in_traits
            .get(&(name, method_name_key(&of.func.name)))?;
        Some((*symbol, self.declarations.get(symbol)?))
    }

    /// The whole clause of a method in a trait: its own names, and what the default body
    /// and the methods of the `impl` blocks have and need.
    fn clause_of_trait(&self, symbol: ir::SymbolId) -> Effects {
        let mut clause: Effects = self.declarations[&symbol]
            .func
            .capabilities
            .iter()
            .cloned()
            .collect();
        for (other, declaration) in &self.declarations {
            let in_trait = self.method_in_trait(declaration);
            if in_trait.is_some_and(|(found, _)| found == symbol) {
                clause.extend(declaration.func.capabilities.iter().cloned());
                clause.extend(self.of_functions.get(other).into_iter().flatten().cloned());
            }
        }
        clause
    }
}

impl<'a> Checker<'a> {
    /// Records that the current function uses the one of `sig` at `span`.
    pub(super) fn use_capabilities(&mut self, name: &str, sig: &FnSig, way: Way, span: Span) {
        let used = match sig.symbol {
            Some(symbol) => Used::Function(symbol),
            None if sig.capabilities.is_empty() => return,
            None => Used::Builtin(name.to_string()),
        };
        self.record_use(span, used, way);
    }

    /// Records a use of the function `symbol`.
    pub(super) fn use_capabilities_of(&mut self, symbol: ir::SymbolId, span: Span) {
        let used = Used::Function(symbol);
        let way = Way::Call;
        self.record_use(span, used, way);
    }

    /// Records that a value goes away at the point.
    pub(super) fn use_capabilities_of_drop(&mut self, point: &DropPoint) {
        let way = Way::Drop(Box::new((point.ending.clone(), point.ty.clone())));
        self.record_use(point.span, Used::Function(point.method), way);
    }

    fn record_use(&mut self, span: Span, used: Used, way: Way) {
        // The value of a field or a constant is outside of every function.
        let symbol = self
            .current_symbol
            .filter(|_| self.current_function.is_some());
        if let Some(symbol) = symbol {
            self.capability_uses.entry(symbol).or_default().push(Use {
                span,
                used,
                way,
                in_closure: self.closure_depth > 0,
            });
        }
    }

    pub(super) fn check_capabilities(&mut self) {
        let uses = std::mem::take(&mut self.capability_uses);
        let builtins = std::mem::take(&mut self.functions);
        let needs = Needs::find(self.declarations(), &uses, &builtins);
        for (symbol, declaration) in &needs.declarations {
            self.report_missing_capabilities(&needs, *symbol, declaration);
            self.report_more_than_trait(&needs, declaration);
        }
        for (symbol, needed) in &needs.of_functions {
            let declaration = needs.declarations.get(symbol);
            if declaration.is_none_or(Declaration::is_std) {
                continue;
            }
            let ways = needed.iter().filter_map(|capability| {
                let (names, _) = needs.way_to(*symbol, capability)?;
                Some((capability.clone(), names))
            });
            self.capability_usage.insert(*symbol, ways.collect());
        }
        drop(needs);
        self.functions = builtins;
        self.capability_uses = uses;
    }

    fn declarations(&self) -> BTreeMap<ir::SymbolId, Declaration<'a>> {
        let mut found = BTreeMap::new();
        for (index, item) in self.program.items.iter().enumerate() {
            let (functions, role) = match item {
                ir::Item::Function(func) => (std::slice::from_ref(func), Role::Function),
                ir::Item::Impl(def) if def.is_inherent => (def.methods.as_slice(), Role::Function),
                ir::Item::Impl(def) => (def.methods.as_slice(), Role::OfTrait(&def.trait_name)),
                ir::Item::Trait(def) => (def.methods.as_slice(), Role::InTrait(&def.name)),
                _ => continue,
            };
            let module = self.module_name_for_item(index);
            for func in functions {
                let mut role = role;
                if func.default_method == ir::DefaultMethod::Body {
                    // Its last bound of the first type parameter is the trait.
                    let of_trait = func.generics.first().and_then(|it| it.bounds.last());
                    role = of_trait.map_or(role, |name| Role::OfTrait(name));
                }
                let module = module.clone();
                found.insert(func.symbol, Declaration { func, module, role });
            }
        }
        found
    }

    fn report_missing_capabilities(
        &mut self,
        needs: &Needs<'_, 'a>,
        symbol: ir::SymbolId,
        declaration: &Declaration<'a>,
    ) {
        let missing = needs.missing(symbol);
        if missing.is_empty() {
            return;
        }
        let func = declaration.func;
        let name = &func.name;
        let in_trait = needs.method_in_trait(declaration);
        let mut clause: Effects = func.capabilities.iter().cloned().collect();
        clause.extend(needs.of_functions[&symbol].iter().cloned());
        for capability in &missing {
            let Some((names, first)) = needs.way_to(symbol, capability) else {
                continue;
            };
            let clause_name = self.effect_names_in([capability], &declaration.module);
            let message = match (&first.way, in_trait) {
                (Way::Drop(drop), Some((_, method))) if declaration.is_inherited() => format!(
                    "the default body of '{}' lets a value go in '{name}', and the `drop` method of '{}' requires capability '{capability}'",
                    method.key(),
                    drop.1
                ),
                _ => format!(
                    "function '{name}' requires capability '{capability}' via call path {}",
                    names.join(" -> ")
                ),
            };
            let file = self.file_of_module(&declaration.module);
            let mut error = Diagnostic::error("E2009", message, file, first.span);
            let lacks_it =
                |method: &Declaration<'_>| !method.func.capabilities.contains(capability);
            let in_trait = in_trait.filter(|(_, method)| lacks_it(method));
            let clause_text = format!("`capabilities {{ {} }}`", clause_name.list());
            let imports = clause_name.and_imports();
            error = error.with_help(match in_trait {
                Some((_, method)) if method.is_std() => format!(
                    "'{}' of `std` has no {clause_text}, so do without it here",
                    method.key()
                ),
                Some((_, method)) if declaration.is_inherited() || is_default_body(func) => {
                    format!("declare {clause_text} on '{}'{imports}", method.key())
                }
                Some((_, method)) => format!(
                    "declare {clause_text} on '{name}' and on '{}'{imports}",
                    method.key()
                ),
                None => format!("declare {clause_text} on '{name}'{imports}"),
            });
            if let Some(help) = explain_way(first, &names) {
                error = error.with_help(help);
            }
            if let Some(help) = value_instead(capability) {
                error = error.with_help(help);
            }
            if in_trait.is_none_or(|(_, method)| !method.is_std()) {
                if !declaration.is_inherited() && !is_default_body(func) {
                    error = self.with_capability_fix(error, declaration, &clause);
                }
                if let Some((symbol, method)) = in_trait {
                    let clause = needs.clause_of_trait(symbol);
                    error = self.with_capability_fix(error, method, &clause);
                }
            }
            self.diagnostics.push(error);
        }
    }

    /// Reports a method of an `impl` with a capability that the trait does not have. Who
    /// knows only the trait would run it without a clause.
    fn report_more_than_trait(&mut self, needs: &Needs<'_, 'a>, declaration: &Declaration<'a>) {
        let func = declaration.func;
        if !func.default_method.is_none() || func.capabilities.is_empty() {
            return;
        }
        let Some((symbol, method)) = needs.method_in_trait(declaration) else {
            return;
        };
        let of_trait = method.func;
        // An effect that the trait does not have is an error already.
        let is_reported = |it| func.effects.contains(it) && !of_trait.effects.contains(it);
        let more = func.capabilities.iter();
        let more: Vec<_> = more
            .filter(|it| !of_trait.capabilities.contains(it) && !is_reported(it))
            .collect();
        if more.is_empty() {
            return;
        }
        let more = self.effect_names_in(more, &declaration.module);
        let message = format!(
            "method '{}' does not match trait signature: it has capabilities that the trait does not declare: {}",
            method.key().replace("::", "."),
            more.list_of_program()
        );
        let clause = format!("`capabilities {{ {} }}`", more.list());
        let file = self.file_of_module(&declaration.module);
        let error = Diagnostic::error("E1108", message, file, func.span);
        let error = match method.is_std() {
            true => error.with_help(format!(
                "the trait is one of `std`, so do without {clause} here"
            )),
            false => {
                let error = error.with_help(format!(
                    "declare {clause} in the method of the trait too, or do without it here"
                ));
                self.with_capability_fix(error, method, &needs.clause_of_trait(symbol))
            }
        };
        self.diagnostics.push(error);
    }

    fn with_capability_fix(
        &mut self,
        error: Diagnostic,
        declaration: &Declaration<'_>,
        clause: &Effects,
    ) -> Diagnostic {
        let func = declaration.func;
        let file = self.file_of_module(&declaration.module);
        let Some(source) = self.cached_source(file) else {
            return error;
        };
        let names = self.effect_names_in(clause, &declaration.module);
        let fix =
            self.capability_declaration_fix(&func.name, &source, func.span, func.body.span, &names);
        // The edit is in the file of the error, or an agent would write it there.
        let is_same_file = error.spans.first().is_some_and(|it| it.file == file);
        with_clause_fix(error, fix.filter(|_| is_same_file), &names, &source)
    }

    fn file_of_module(&self, module: &str) -> &'a str {
        let files = self.module_files;
        let file = files.and_then(|files| files.get(module));
        file.map_or(self.entry_file, String::as_str)
    }
}

fn is_default_body(func: &ir::Function) -> bool {
    func.default_method == ir::DefaultMethod::Body
}

fn explain_way(first: &Use, names: &[String]) -> Option<String> {
    match &first.way {
        Way::Call if first.in_closure => Some(
            "who writes the closure needs the capability, and who calls it does not".to_string(),
        ),
        Way::Call => None,
        Way::Value => {
            let used = names.get(1).map(|it| method_name_key(it))?;
            Some(format!(
                "'{used}' is a value here: who makes the value needs the capability, and who calls it does not"
            ))
        }
        Way::Drop(drop) => Some(format!(
            "{}, and the `drop` method of '{}' has the capability",
            drop.0.describe(),
            drop.1
        )),
    }
}

/// What a function can take in place of a capability.
fn value_instead(capability: &str) -> Option<String> {
    let ty = match capability {
        "fs" => "`FileHandle` or a `Dir`",
        "net" => "`TcpStream`",
        "proc" => "`ProcHandle`",
        _ => return None,
    };
    Some(format!(
        "or take a value that is open already, such as a {ty}: its functions need no capability"
    ))
}
