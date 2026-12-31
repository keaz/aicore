//! Warnings for imports, functions, constants, types, effects, capabilities and variables that
//! nothing uses. The variables are reported always, and the others with `--warn-unused`.
//!
//! The rule of the compiler (`crate::type_names`) says what a name stands for,
//! and the type checker says which function a call reaches. In doubt, a name
//! counts as used. The fix for an import removes it from the file, so the
//! compiler has to accept the file without the import too.

mod items;

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::{self, decode_internal_const, decode_internal_type_alias};
use crate::diagnostics::{attach_line_columns_with_source, Confidence, Diagnostic, SuggestedFix};
use crate::driver::{has_errors, FrontendOptions, FrontendOutput};
use crate::effects::KNOWN_EFFECTS;
use crate::ir;
use crate::lsp_names::{item_with_code_of, struct_let, written_functions, FunctionAt};
use crate::ownership;
use crate::parser::STRUCT_LET_TMP_PREFIX;
use crate::span::Span;
use crate::type_names::{dotted_path, is_known_trait, is_std, Group, Modules, Names};

pub use items::PackageItems;

const UNUSED_VARIABLE_CODE: &str = "E6006";
const UNUSED_EFFECT_CODE: &str = "E2024";
const UNUSED_CAPABILITY_CODE: &str = "E2030";

/// The warnings for one program, as `liyana check --warn-unused` gives them for its entry file.
/// `source` is the text of this file, and `options` are the ones that `front` was made with.
/// A program with errors has no warnings, because an error can hide a use.
pub fn analyze_unused_warnings(
    front: &FrontendOutput,
    options: FrontendOptions,
    source: &str,
) -> Vec<Diagnostic> {
    let mut items = PackageItems::default();
    let of_entry = items.add(front, options, source);
    let mut diagnostics = items.warnings();
    diagnostics.extend(of_entry);
    diagnostics
}

/// The warnings for the variables of the entry file of a program without errors. They
/// have the position of each variable.
pub fn unused_variables(front: &FrontendOutput) -> Vec<Diagnostic> {
    unused_variables_with_sources(front, &crate::package_loader::ON_DISK)
}

/// The text and byte offsets must be those of the same editor revision.
pub(crate) fn unused_variables_with_sources(
    front: &FrontendOutput,
    sources: &crate::package_loader::Sources,
) -> Vec<Diagnostic> {
    if has_errors(&front.diagnostics) {
        return Vec::new();
    }
    let Some(source) = crate::package_loader::source_text(sources, &front.file) else {
        return Vec::new();
    };
    let modules = modules_of(front);
    let mut diagnostics = variables(front, &Uses::collect(front, &modules), &source);
    attach_line_columns_with_source(&mut diagnostics, &front.file, &source);
    diagnostics
}

fn modules_of(front: &FrontendOutput) -> Modules<'_> {
    Modules {
        of_items: &front.item_modules,
        imports: &front.resolution.module_imports,
        packages: &front.resolution.module_packages,
        files: &front.module_files,
        entry_file: &front.file,
    }
}

fn variables(front: &FrontendOutput, uses: &Uses, source: &str) -> Vec<Diagnostic> {
    let labels = labels_of_arguments(front, &uses.functions);
    let holes = &front.typecheck.holes;
    let mut diagnostics = Vec::new();
    for (index, item) in front.ast.items.iter().enumerate() {
        if uses.names.module_of(index) != uses.names.module() {
            continue;
        }
        // The trait says which parameters a method has.
        let (functions, needs_params) = match item {
            ast::Item::Function(func) if !is_internal_function(func) => {
                (std::slice::from_ref(func), true)
            }
            ast::Item::Impl(def) => (def.methods.as_slice(), def.is_inherent),
            ast::Item::Trait(def) => (def.methods.as_slice(), false),
            _ => continue,
        };
        let is_trait = matches!(item, ast::Item::Trait(_));
        for func in functions.iter().filter(|it| !is_trait || it.is_default) {
            // The code that goes in the place of a `_` can use them.
            let has_hole = holes.iter().any(|hole| {
                hole.file == front.file
                    && func.span.start <= hole.span.start
                    && hole.span.end <= func.span.end
            });
            if func.is_extern || func.is_intrinsic || has_hole {
                continue;
            }
            let params = needs_params.then_some(&labels);
            let found = collect_unused_variable_warnings(func, params, &front.file, source);
            diagnostics.extend(found);
        }
    }
    diagnostics
}

fn is_main(item: &ast::Item) -> bool {
    matches!(item, ast::Item::Function(it) if it.name == "main")
}

/// Whether another module can use the public items of the entry file.
fn is_library(front: &FrontendOutput, uses: &Uses) -> bool {
    let module = uses.names.module();
    let mut items = front.ast.items.iter().enumerate();
    let has_main =
        items.any(|(index, item)| is_main(item) && uses.names.module_of(index) == module);
    let is_imported = front.resolution.module_imports.iter();
    !has_main
        || is_imported
            .filter(|(from, _)| *from != module)
            .any(|(_, imports)| imports.contains(module))
}

/// The effects of the entry file that no function of it has.
fn unused_effects(front: &FrontendOutput, uses: &Uses) -> Vec<Diagnostic> {
    let is_library = is_library(front, uses);
    let is_used = |index: usize| {
        let mut used = uses.of_items.values();
        used.any(|used| used.contains(&(index, None)))
    };
    let mut diagnostics = Vec::new();
    for (index, item) in front.ast.items.iter().enumerate() {
        let ast::Item::Effect(def) = item else {
            continue;
        };
        let is_public = is_library && def.visibility != ast::Visibility::Private;
        if uses.names.module_of(index) != uses.names.module() || is_public || is_used(index) {
            continue;
        }
        diagnostics.push(
            Diagnostic::warning(
                UNUSED_EFFECT_CODE,
                format!("no function has the effect '{}'", def.name),
                &front.file,
                def.span,
            )
            .with_help("remove the declaration, or name the effect in `effects { ... }`"),
        );
    }
    diagnostics
}

/// The names in a `capabilities` clause that the body does not need. A method in a trait
/// allows them to every `impl`, and with the clause for a declared effect the author says
/// that the function itself does the work, so both stay.
fn unused_capabilities(front: &FrontendOutput, uses: &Uses, source: &str) -> Vec<Diagnostic> {
    // A test without a clause has the capabilities of `liyana test`.
    let has_clause = |index: usize| match front.ast.items.get(index) {
        Some(ast::Item::Function(func)) => !func.capabilities.is_empty(),
        _ => true,
    };
    let own = front.ir.items.iter().enumerate();
    let own = own.filter(|(index, _)| uses.names.module_of(*index) == uses.names.module());
    let own = own.filter(|(index, _)| has_clause(*index));
    let functions = own.flat_map(|(_, item)| match item {
        ir::Item::Function(func) => std::slice::from_ref(func),
        ir::Item::Impl(def) => def.methods.as_slice(),
        _ => &[],
    });
    let written = functions.filter(|func| func.default_method.is_none() && !func.is_intrinsic);
    let mut diagnostics = Vec::new();
    for func in written {
        let needed = front.typecheck.capability_usage.get(&func.symbol);
        let is_unused = |name: &&String| {
            KNOWN_EFFECTS.contains(&name.as_str())
                && needed.is_none_or(|needed| !needed.contains_key(*name))
        };
        let unused: Vec<&String> = func.capabilities.iter().filter(is_unused).collect();
        if unused.is_empty() {
            continue;
        }
        let names: Vec<_> = unused.iter().map(|name| format!("'{name}'")).collect();
        let (noun, names) = match names.len() {
            1 => ("capability", names[0].clone()),
            _ => ("capabilities", names.join(", ")),
        };
        let warning = Diagnostic::warning(
            UNUSED_CAPABILITY_CODE,
            format!("function '{}' does not need the {noun} {names}", func.name),
            &front.file,
            func.span,
        )
        .with_help(
            "`capabilities { .. }` names what the function uses without a value for it; `effects { .. }` stays as it is",
        );
        let fix = clause_without(source, func, &unused);
        diagnostics.push(match fix {
            Some(fix) => warning.with_fix(fix),
            None => warning,
        });
    }
    diagnostics
}

/// The edit that takes the names out of the clause, or the clause out of the signature.
fn clause_without(source: &str, func: &ir::Function, unused: &[&String]) -> Option<SuggestedFix> {
    let start = func.span.start;
    let signature = source.get(start..func.body.span.start)?;
    let (from, to) = crate::typecheck::capabilities_clause(signature)?;
    let clause = &signature[from..to];
    // The written names, because the declared ones can have a path.
    let (_, names) = clause.split_once('{')?;
    let names = names.trim_end_matches('}').split(',').map(str::trim);
    let names: Vec<_> = names
        .filter(|name| !name.is_empty() && !unused.iter().any(|it| it == name))
        .collect();
    let (from, replacement) = match names.is_empty() {
        true => (signature[..from].trim_end().len(), String::new()),
        false => (from, format!("capabilities {{ {} }}", names.join(", "))),
    };
    Some(SuggestedFix {
        message: format!("take what '{}' does not need out of its clause", func.name),
        replacement: Some(replacement),
        start: Some(start + from),
        end: Some(start + to),
        confidence: Confidence::Certain,
    })
}

/// The names in front of arguments, `f(name: value)`. A parameter with such a
/// name cannot get another one without a change of the call.
fn labels_of_arguments(front: &FrontendOutput, functions: &Functions) -> BTreeSet<String> {
    let mut labels = BTreeSet::new();
    visit_calls(front, functions, |_, expr| {
        if let ir::ExprKind::Call { arg_names, .. } = &expr.kind {
            labels.extend(arg_names.iter().flatten().cloned());
        }
    });
    labels
}

type Functions = BTreeMap<ir::SymbolId, FunctionAt>;

/// An item of the program, or with a number the method of an `impl` without a trait.
type Node = (usize, Option<usize>);

/// Visits the expressions of the program with the place that each one is in.
fn visit_calls(
    front: &FrontendOutput,
    functions: &Functions,
    mut visit: impl FnMut(Node, &ir::Expr),
) {
    for (index, item) in front.ir.items.iter().enumerate() {
        for func in item.functions() {
            let Some(index) = item_with_code_of(front, functions, index, func) else {
                continue;
            };
            let at = functions.get(&func.symbol).filter(|at| at.item == index);
            let at = (index, at.and_then(|at| at.method));
            let contracts = front.ir.own_clauses(func);
            contracts.for_each(|expr| ownership::visit_expr(expr, &mut |it| visit(at, it)));
            ownership::visit_block(&func.body, &mut |expr| visit(at, expr));
        }
        if let ir::Item::Struct(def) = item {
            let defaults = def.fields.iter().flat_map(|field| &field.default_value);
            let exprs = defaults.chain(&def.invariant);
            exprs.for_each(|expr| ownership::visit_expr(expr, &mut |it| visit((index, None), it)));
        }
    }
}

/// What the files of the program outside of `std` use.
struct Uses<'a> {
    program: &'a ast::Program,
    /// In the module of the entry file, after the uses are collected.
    names: Names<'a>,
    /// The enums with a variant of this name.
    variants: BTreeMap<&'a str, Vec<usize>>,
    /// The methods of each `impl` and of each trait by name: the item, the number of the
    /// method there, and the type of the `impl`.
    methods: BTreeMap<&'a str, Vec<((usize, usize), Vec<usize>)>>,
    /// For each module, the modules that declare something it uses.
    modules: BTreeMap<String, BTreeSet<String>>,
    /// The modules with an `impl` for a type of another one.
    with_impls: BTreeSet<String>,
    /// Where the functions that a call can name are written.
    functions: Functions,
    of_items: BTreeMap<Node, BTreeSet<Node>>,
    /// The place of the use.
    at: Node,
}

impl<'a> Uses<'a> {
    fn collect(front: &'a FrontendOutput, modules: &'a Modules<'a>) -> Self {
        let program = &front.ast;
        let mut variants: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (index, item) in program.items.iter().enumerate() {
            if let ast::Item::Enum(def) = item {
                for variant in &def.variants {
                    variants.entry(&variant.name).or_default().push(index);
                }
            }
        }
        let mut uses = Uses {
            program,
            names: Names::collect(program, modules),
            variants,
            methods: BTreeMap::new(),
            modules: BTreeMap::new(),
            with_impls: BTreeSet::new(),
            functions: BTreeMap::new(),
            of_items: BTreeMap::new(),
            at: (0, None),
        };
        let modules_of_items: Vec<_> = (0..program.items.len())
            .map(|index| uses.names.module_of(index))
            .collect();
        for (index, item) in program.items.iter().enumerate() {
            let types = match item {
                ast::Item::Impl(def) => {
                    uses.implementation(index, def);
                    uses.types_of_impl(index, def)
                }
                ast::Item::Trait(_) => Vec::new(),
                _ => continue,
            };
            if !is_std(&modules_of_items[index]) {
                for (method, func) in item.functions().iter().enumerate() {
                    let found = ((index, method), types.clone());
                    uses.methods.entry(&func.name).or_default().push(found);
                }
            }
        }
        for (index, item) in program.items.iter().enumerate() {
            if !is_std(&modules_of_items[index]) {
                uses.names.enter(modules_of_items[index].clone());
                uses.at = (index, None);
                uses.visit_item(item);
            }
        }
        // Methods, and calls that the compiler adds.
        let functions = written_functions(front, &modules_of_items);
        // The methods that an `impl` takes from its trait.
        let inherited: BTreeMap<_, _> = (front.ir.items.iter().enumerate())
            .flat_map(|(index, item)| item.functions().iter().map(move |it| (index, it)))
            .filter(|(_, func)| func.default_method == ir::DefaultMethod::Inherited)
            .map(|(index, func)| (func.symbol, index))
            .collect();
        visit_calls(front, &functions, |(item, method), expr| {
            let ir::ExprKind::Call { callee, symbol, .. } = &expr.kind else {
                return;
            };
            if is_std(&modules_of_items[item]) {
                return;
            }
            uses.names.enter(modules_of_items[item].clone());
            uses.at = uses.node(item, method);
            let symbol = symbol.or_else(|| front.typecheck.call_symbols.get(&expr.node).copied());
            let Some(symbol) = symbol else {
                if let ir::ExprKind::FieldAccess { field, .. } = &callee.kind {
                    uses.method(field, &[]);
                }
                return;
            };
            if let Some(at) = functions.get(&symbol) {
                uses.function(at.item, at.method);
            }
            if let Some(item) = inherited.get(&symbol) {
                uses.function(*item, None);
            }
        });
        uses.functions = functions;
        uses.names.enter_entry();
        uses
    }

    /// The place of a function. The methods of a trait, and those of an `impl` of one, count
    /// as one.
    fn node(&self, item: usize, method: Option<usize>) -> Node {
        let is_inherent =
            matches!(&self.program.items[item], ast::Item::Impl(def) if def.is_inherent);
        (item, method.filter(|_| is_inherent))
    }

    fn mark(&mut self, item: usize) {
        self.mark_node((item, None));
    }

    fn mark_node(&mut self, node: Node) {
        let of_module = self.names.module().to_string();
        let module = self.names.module_of(node.0);
        self.modules.entry(of_module).or_default().insert(module);
        self.of_items.entry(self.at).or_default().insert(node);
    }

    /// A function or a method in `item`. The call of a method needs its trait.
    fn function(&mut self, item: usize, method: Option<usize>) {
        self.mark_node(self.node(item, method));
        if let ast::Item::Impl(def) = &self.program.items[item] {
            for item in self.found_from(item, &def.trait_name, Group::Traits) {
                self.mark(item);
            }
        }
    }

    /// The method `name` of one of the types `owners`, or of any type when none of these
    /// has it.
    fn method(&mut self, name: &str, owners: &[usize]) {
        let named = self.methods.get(name).cloned().unwrap_or_default();
        let is_of_owner = |types: &[usize]| types.iter().any(|it| owners.contains(it));
        let has_owner = named.iter().any(|(_, types)| is_of_owner(types));
        for ((item, method), types) in named {
            if !has_owner || is_of_owner(&types) {
                self.function(item, Some(method));
            }
        }
    }

    /// The type of the `impl` in `item`. None for a type of the language and for `impl[T]`.
    fn types_of_impl(&mut self, item: usize, def: &ast::ImplDef) -> Vec<usize> {
        if def.is_inherent {
            return self.found_from(item, &def.trait_name, Group::Types);
        }
        let head = def.target.as_ref().or(def.trait_args.first());
        match head.map(|ty| &ty.kind) {
            Some(ast::TypeKind::Named { name, .. })
                if !def.generics.iter().any(|it| it.name == *name) =>
            {
                self.found_from(item, name, Group::Types)
            }
            _ => Vec::new(),
        }
    }

    /// The trait and the type that have to be used for an `impl` of a trait to matter, without
    /// those of `std` and of the language.
    fn needs_of_impl(&mut self, item: usize, def: &ast::ImplDef) -> Vec<Node> {
        let mut found = vec![self.types_of_impl(item, def)];
        // The compiler itself calls the methods of these traits.
        if !is_known_trait(&def.trait_name) {
            found.push(self.found_from(item, &def.trait_name, Group::Traits));
        }
        let needs = found.into_iter().filter_map(|found| match found[..] {
            [one] if !is_std(&self.names.module_of(one)) => Some(one),
            _ => None,
        });
        // The type behind an alias can be used without the alias.
        let is_alias = |item: &usize| matches!(self.program.items[*item], ast::Item::Function(_));
        needs
            .filter(|item| !is_alias(item))
            .map(|item| (item, None))
            .collect()
    }

    fn found(&self, path: &str, group: Group) -> Vec<usize> {
        match path.rsplit_once('.') {
            Some((module, name)) => self.names.find_in(module, name, group),
            None => self.names.find_all(path, group),
        }
    }

    /// What `path` stands for in the module of the item `item`.
    fn found_from(&mut self, item: usize, path: &str, group: Group) -> Vec<usize> {
        let current = self.names.module().to_string();
        self.names.enter(self.names.module_of(item));
        let found = self.found(path, group);
        self.names.enter(current);
        found
    }

    /// An `impl` in another module. The import of a module can be there for an
    /// `impl` whose trait and type come from elsewhere.
    fn implementation(&mut self, item: usize, def: &ast::ImplDef) {
        let types = def.target.iter().chain(def.trait_args.first());
        let heads = types.filter_map(|ty| match &ty.kind {
            ast::TypeKind::Named { name, .. } => Some(name),
            _ => None,
        });
        let module = self.names.module_of(item);
        for head in heads {
            let found = self.found_from(item, head, Group::Types);
            if found.iter().any(|it| self.names.module_of(*it) != module) {
                self.with_impls.insert(module.clone());
            }
        }
    }

    fn visit_name(&mut self, path: &str, group: Group) {
        if let Some((module, _)) = path.rsplit_once('.') {
            let named = self.names.modules_named(module);
            let of_module = self.names.module().to_string();
            self.modules.entry(of_module).or_default().extend(named);
        }
        for item in self.found(path, group) {
            self.mark(item);
        }
    }

    /// The enum of a variant that is written without it.
    fn visit_variant(&mut self, name: &str) {
        for item in self.variants.get(name).cloned().unwrap_or_default() {
            self.mark(item);
        }
    }

    /// A function, a constant, a constructor or `Owner::member`.
    fn visit_value(&mut self, path: &str) {
        if let Some((owner, member)) = path.split_once("::") {
            self.visit_name(owner, Group::Types);
            self.visit_name(owner, Group::Traits);
            let owners = self.found(owner, Group::Types);
            return self.method(member, &owners);
        }
        self.visit_name(path, Group::Values);
        self.visit_name(path, Group::Types);
        self.visit_variant(path);
    }

    fn visit_item(&mut self, item: &ast::Item) {
        match item {
            ast::Item::Function(func) => self.visit_function(func),
            ast::Item::Struct(def) => {
                self.visit_attributes(&def.attrs);
                self.visit_generics(&def.generics);
                for field in &def.fields {
                    self.visit_type_expr(&field.ty);
                    field
                        .default_value
                        .iter()
                        .for_each(|it| self.visit_expr(it));
                }
                def.invariant.iter().for_each(|it| self.visit_expr(it));
            }
            ast::Item::Enum(def) => {
                self.visit_attributes(&def.attrs);
                self.visit_generics(&def.generics);
                for variant in &def.variants {
                    variant
                        .payload
                        .iter()
                        .for_each(|it| self.visit_type_expr(it));
                }
            }
            ast::Item::Trait(def) => {
                self.visit_generics(&def.generics);
                for supertrait in &def.supertraits {
                    self.visit_name(&supertrait.name, Group::Traits);
                    let args = supertrait.args.iter();
                    args.for_each(|ty| self.visit_type_expr(ty));
                }
                self.visit_associated_types(&def.types);
                def.methods.iter().for_each(|it| self.visit_function(it));
            }
            ast::Item::Impl(def) => {
                self.visit_generics(&def.generics);
                self.visit_name(&def.trait_name, Group::Traits);
                self.visit_name(&def.trait_name, Group::Types);
                let types = def.trait_args.iter().chain(&def.target);
                types.for_each(|ty| self.visit_type_expr(ty));
                self.visit_associated_types(&def.types);
                let item = self.at.0;
                for (method, func) in def.methods.iter().enumerate() {
                    self.at = self.node(item, Some(method));
                    self.visit_function(func);
                    if self.at.1.is_some() {
                        self.mark(item);
                    }
                }
            }
            ast::Item::Effect(_) => {}
        }
    }

    /// The names in `#[attribute(name)]`.
    fn visit_attributes(&mut self, attrs: &[ast::Attribute]) {
        for arg in attrs.iter().flat_map(|attr| &attr.args) {
            let (ast::AttributeArg::Positional(value) | ast::AttributeArg::Named { value, .. }) =
                arg;
            if let ast::AttributeValueKind::Ident(name) = &value.kind {
                self.visit_value(name);
                self.visit_name(name, Group::Traits);
            }
        }
    }

    fn visit_function(&mut self, func: &ast::Function) {
        self.visit_attributes(&func.attrs);
        self.visit_generics(&func.generics);
        let types = func.params.iter().map(|it| &it.ty).chain([&func.ret_type]);
        types.for_each(|ty| self.visit_type_expr(ty));
        let contracts = func.requires.iter().chain(&func.ensures);
        contracts.for_each(|expr| self.visit_expr(expr));
        let effects = func.effects.iter().chain(&func.capabilities);
        let declared = effects.filter(|name| !KNOWN_EFFECTS.contains(&name.as_str()));
        declared.for_each(|name| self.visit_name(name, Group::Effects));
        self.visit_block(&func.body);
    }

    /// The traits of `T: Trait`, and what the bounds say about associated types.
    fn visit_generics(&mut self, generics: &[ast::GenericParam]) {
        let items = || generics.iter().flat_map(|generic| &generic.items);
        let bounds = generics.iter().flat_map(|generic| &generic.bounds);
        for bound in bounds.chain(items().flat_map(|it| &it.bounds)) {
            self.visit_name(bound, Group::Traits);
        }
        for item in items() {
            self.visit_type_expr(&item.owner);
            let equal = item.equal.iter();
            equal.for_each(|it| self.visit_type_expr(&it.ty));
        }
    }

    fn visit_associated_types(&mut self, types: &[ast::AssociatedType<ast::TypeExpr>]) {
        for def in types {
            let bounds = def.bounds.iter();
            bounds.for_each(|bound| self.visit_name(bound, Group::Traits));
            def.ty.iter().for_each(|ty| self.visit_type_expr(ty));
        }
    }

    fn visit_type_expr(&mut self, ty: &ast::TypeExpr) {
        match &ty.kind {
            ast::TypeKind::Named { name, args } => {
                match ast::associated_type(ty) {
                    // `Source[T]::Item` names a trait.
                    Some((owner, _)) => {
                        if let ast::TypeKind::Named { name, .. } = &owner.kind {
                            self.visit_name(name, Group::Traits);
                        }
                    }
                    None => self.visit_name(name, Group::Types),
                }
                args.iter().for_each(|arg| self.visit_type_expr(arg));
            }
            ast::TypeKind::WithEffects { result, effects } => {
                self.visit_type_expr(result);
                let declared = effects.iter().map(|it| &it.name);
                let declared = declared.filter(|name| !KNOWN_EFFECTS.contains(&name.as_str()));
                declared.for_each(|name| self.visit_name(name, Group::Effects));
            }
            ast::TypeKind::DynTrait { trait_name } => self.visit_name(trait_name, Group::Traits),
            ast::TypeKind::Unit | ast::TypeKind::Hole => {}
        }
    }

    fn visit_block(&mut self, block: &ast::Block) {
        for stmt in &block.stmts {
            match stmt {
                ast::Stmt::Let { name, ty, expr, .. } => {
                    if let Some((_, strukt)) = struct_let(name) {
                        self.visit_name(strukt, Group::Types);
                    }
                    ty.iter().for_each(|ty| self.visit_type_expr(ty));
                    self.visit_expr(expr);
                }
                ast::Stmt::Assign { path, expr, .. } => {
                    let indices = ast::place_index_exprs(path);
                    indices.into_iter().for_each(|it| self.visit_expr(it));
                    self.visit_expr(expr);
                }
                ast::Stmt::Expr { expr, .. } | ast::Stmt::Assert { expr, .. } => {
                    self.visit_expr(expr);
                }
                ast::Stmt::Return { expr, .. } => expr.iter().for_each(|it| self.visit_expr(it)),
            }
        }
        block.tail.iter().for_each(|tail| self.visit_expr(tail));
    }

    fn visit_expr(&mut self, expr: &ast::Expr) {
        use ast::ExprKind::*;
        match &expr.kind {
            Int(..) | Float(..) | Bool(_) | Char(_) | String(_) | Unit | Continue { .. } => {}
            Var(name) => match name.strip_prefix(ast::CAST_BUILTIN_PREFIX) {
                Some(ty) => {
                    let is_name = |c: char| c == '_' || c == '.' || c.is_alphanumeric();
                    let names = ty.split(|c| !is_name(c));
                    names.for_each(|name| self.visit_name(name, Group::Types));
                }
                None => self.visit_value(name),
            },
            TemplateLiteral { args, .. } => args.iter().for_each(|arg| self.visit_expr(arg)),
            Call {
                callee,
                args,
                type_args,
                ..
            } => {
                self.visit_expr(callee);
                type_args.iter().for_each(|ty| self.visit_type_expr(ty));
                args.iter().for_each(|arg| self.visit_expr(arg));
            }
            Closure {
                params,
                ret_type,
                body,
            } => {
                let types = params.iter().flat_map(|param| &param.ty).chain(ret_type);
                types.for_each(|ty| self.visit_type_expr(ty));
                self.visit_block(body);
            }
            If {
                cond,
                then_block,
                else_block,
            } => {
                self.visit_expr(cond);
                self.visit_block(then_block);
                self.visit_block(else_block);
            }
            While { cond, body, .. } => {
                self.visit_expr(cond);
                self.visit_block(body);
            }
            Loop { body, .. } => self.visit_block(body),
            Break { expr, .. } | Return { expr } => {
                expr.iter().for_each(|expr| self.visit_expr(expr));
            }
            Match { expr, arms } => {
                self.visit_expr(expr);
                for arm in arms {
                    self.visit_pattern(&arm.pattern);
                    arm.guard.iter().for_each(|guard| self.visit_expr(guard));
                    self.visit_expr(&arm.body);
                }
            }
            Binary { lhs, rhs, .. } => {
                self.visit_expr(lhs);
                self.visit_expr(rhs);
            }
            Unary { expr, .. } | Borrow { expr, .. } | Await { expr } | Try { expr } => {
                self.visit_expr(expr);
            }
            UnsafeBlock { block } | Block { block } => self.visit_block(block),
            StructInit { name, fields } => {
                self.visit_value(name);
                fields.iter().for_each(|(_, it, _)| self.visit_expr(it));
            }
            FieldAccess { base, .. } => {
                if let Some(path) = dotted_path(expr) {
                    self.visit_value(&path);
                }
                self.visit_expr(base);
            }
        }
    }

    fn visit_pattern(&mut self, pattern: &ast::Pattern) {
        use ast::PatternKind::*;
        match &pattern.kind {
            Wildcard | Var(_) | Int(..) | Bool(_) | Char(_) | String(_) | Unit | Float(_) => {}
            Range { start, end, .. } => {
                for bound in start.iter().chain(end) {
                    if let ast::RangeBound::Const { name, .. } = bound {
                        self.visit_value(name);
                    }
                }
            }
            Or { patterns } => patterns.iter().for_each(|it| self.visit_pattern(it)),
            Variant { name, args } => {
                self.visit_value(name);
                args.iter().for_each(|arg| self.visit_pattern(arg));
            }
            Struct { name, fields, .. } => {
                self.visit_value(name);
                let patterns = fields.iter().map(|field| &field.pattern);
                patterns.for_each(|it| self.visit_pattern(it));
            }
            Binding { pattern, .. } => self.visit_pattern(pattern),
        }
    }
}

/// A constant or an alias, which the parser writes as a function.
fn is_internal_function(func: &ast::Function) -> bool {
    decode_internal_const(&func.name).is_some() || decode_internal_type_alias(&func.name).is_some()
}

/// Without `labels`, the parameters are no part of the check. A parameter with one of
/// these names gets no fix.
fn collect_unused_variable_warnings(
    func: &ast::Function,
    labels: Option<&BTreeSet<String>>,
    file: &str,
    source: &str,
) -> Vec<Diagnostic> {
    let mut analyzer = VariableAnalyzer::new(file, source);
    analyzer.enter_scope();
    for param in func.params.iter().filter(|param| param.name != "self") {
        let fix = match labels {
            Some(labels) if !labels.contains(&param.name) => {
                prefix_fix(source, param.span, &param.name)
            }
            _ => None,
        };
        analyzer.declare_binding(param.name.clone(), param.span, fix);
        if labels.is_none() {
            analyzer.mark_used(&param.name);
        }
    }
    if let Some(requires) = &func.requires {
        analyzer.visit_expr(requires);
    }
    if let Some(ensures) = &func.ensures {
        analyzer.visit_expr(ensures);
    }
    analyzer.visit_block(&func.body);
    analyzer.exit_scope();
    analyzer.finish()
}

struct VariableAnalyzer<'a> {
    file: &'a str,
    source: &'a str,
    bindings: Vec<Binding>,
    scopes: Vec<Vec<usize>>,
    /// The names in the pattern of the last `let` with a variant or a tuple struct.
    let_names: Vec<PatternVariable>,
    diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone)]
struct Binding {
    name: String,
    span: Span,
    /// The place of the name, and what to write there.
    fix: Option<(Span, String)>,
    used: bool,
}

impl<'a> VariableAnalyzer<'a> {
    fn new(file: &'a str, source: &'a str) -> Self {
        Self {
            file,
            source,
            bindings: Vec::new(),
            scopes: Vec::new(),
            let_names: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    fn finish(self) -> Vec<Diagnostic> {
        self.diagnostics
    }

    fn enter_scope(&mut self) {
        self.scopes.push(Vec::new());
    }

    fn exit_scope(&mut self) {
        let Some(indices) = self.scopes.pop() else {
            return;
        };
        for idx in indices {
            let Some(binding) = self.bindings.get(idx) else {
                continue;
            };
            if binding.used || binding.name.starts_with('_') {
                continue;
            }
            let place = binding
                .fix
                .as_ref()
                .map_or(binding.span, |(place, _)| *place);
            let mut diagnostic = Diagnostic::warning(
                UNUSED_VARIABLE_CODE,
                format!("unused variable '{}'", binding.name),
                self.file,
                place,
            )
            .with_help("prefix with '_' to mark intentionally unused");

            if let Some((span, text)) = &binding.fix {
                diagnostic = diagnostic.with_fix(SuggestedFix {
                    message: format!("prefix unused variable '{}' with '_'", binding.name),
                    replacement: Some(text.clone()),
                    start: Some(span.start),
                    end: Some(span.end),
                    confidence: Confidence::Certain,
                });
            }
            self.diagnostics.push(diagnostic);
        }
    }

    fn declare_binding(&mut self, name: String, span: Span, fix: Option<(Span, String)>) {
        if self.scopes.is_empty() {
            self.enter_scope();
        }
        let idx = self.bindings.len();
        self.bindings.push(Binding {
            name,
            span,
            fix,
            used: false,
        });
        if let Some(scope) = self.scopes.last_mut() {
            scope.push(idx);
        }
    }

    fn mark_used(&mut self, name: &str) {
        if name.contains('.') {
            return;
        }
        for scope in self.scopes.iter().rev() {
            for idx in scope.iter().rev() {
                if let Some(binding) = self.bindings.get_mut(*idx) {
                    if binding.name == name {
                        binding.used = true;
                        return;
                    }
                }
            }
        }
    }

    fn visit_block(&mut self, block: &ast::Block) {
        self.enter_scope();
        for stmt in &block.stmts {
            self.visit_stmt(stmt);
        }
        if let Some(tail) = &block.tail {
            self.visit_expr(tail);
        }
        self.exit_scope();
    }

    fn visit_stmt(&mut self, stmt: &ast::Stmt) {
        match stmt {
            ast::Stmt::Let {
                name, expr, span, ..
            } => {
                self.visit_expr(expr);
                let pattern = ast::let_match_pattern(expr);
                if let Some(pattern) = pattern {
                    self.let_names.clear();
                    collect_pattern_vars(pattern, Rewrite::Name, self.source, &mut self.let_names);
                }
                if pattern.is_some() || ast::is_part_of_let_match(expr) {
                    let known = self.let_names.iter().find(|(known, ..)| known == name);
                    if let Some((name, span, fix)) = known.cloned() {
                        return self.declare_binding(name, span, fix);
                    }
                }
                let place = find_binding_name(self.source, *span, name);
                let text = match place.is_some_and(|at| is_short_field(self.source, expr, at)) {
                    true => format!("{name}: _{name}"),
                    false => format!("_{name}"),
                };
                let fix = place.map(|place| (place, text));
                self.declare_binding(name.clone(), *span, fix);
            }
            ast::Stmt::Assign {
                target, path, expr, ..
            } => {
                self.mark_used(target);
                for index in ast::place_index_exprs(path) {
                    self.visit_expr(index);
                }
                self.visit_expr(expr);
            }
            ast::Stmt::Expr { expr, .. } => self.visit_expr(expr),
            ast::Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    self.visit_expr(expr);
                }
            }
            ast::Stmt::Assert { expr, .. } => self.visit_expr(expr),
        }
    }

    fn visit_expr(&mut self, expr: &ast::Expr) {
        match &expr.kind {
            ast::ExprKind::Var(name) => self.mark_used(name),
            ast::ExprKind::Call { callee, args, .. } => {
                self.visit_expr(callee);
                for arg in args {
                    self.visit_expr(arg);
                }
            }
            ast::ExprKind::TemplateLiteral { args, .. } => {
                for arg in args {
                    self.visit_expr(arg);
                }
            }
            ast::ExprKind::Closure { params, body, .. } => {
                self.enter_scope();
                for param in params {
                    let fix = prefix_fix(self.source, param.span, &param.name);
                    self.declare_binding(param.name.clone(), param.span, fix);
                }
                self.visit_block(body);
                self.exit_scope();
            }
            ast::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.visit_expr(cond);
                self.visit_block(then_block);
                self.visit_block(else_block);
            }
            ast::ExprKind::While { cond, body, .. } => {
                self.visit_expr(cond);
                self.visit_block(body);
            }
            ast::ExprKind::Loop { body, .. } => self.visit_block(body),
            ast::ExprKind::Break { expr, .. } | ast::ExprKind::Return { expr } => {
                if let Some(expr) = expr {
                    self.visit_expr(expr);
                }
            }
            ast::ExprKind::Continue { .. } => {}
            ast::ExprKind::Match { expr, arms } => {
                self.visit_expr(expr);
                for arm in arms {
                    self.enter_scope();
                    self.bind_pattern_vars(&arm.pattern);
                    if let Some(guard) = &arm.guard {
                        self.visit_expr(guard);
                    }
                    self.visit_expr(&arm.body);
                    self.exit_scope();
                }
            }
            ast::ExprKind::Binary { lhs, rhs, .. } => {
                self.visit_expr(lhs);
                self.visit_expr(rhs);
            }
            ast::ExprKind::Unary { expr, .. }
            | ast::ExprKind::Borrow { expr, .. }
            | ast::ExprKind::Await { expr }
            | ast::ExprKind::Try { expr } => self.visit_expr(expr),
            ast::ExprKind::UnsafeBlock { block } | ast::ExprKind::Block { block } => {
                self.visit_block(block)
            }
            ast::ExprKind::StructInit { fields, .. } => {
                for (_, field_expr, _) in fields {
                    self.visit_expr(field_expr);
                }
            }
            ast::ExprKind::FieldAccess { base, .. } => self.visit_expr(base),
            ast::ExprKind::Int(..)
            | ast::ExprKind::Float(..)
            | ast::ExprKind::Bool(_)
            | ast::ExprKind::Char(_)
            | ast::ExprKind::String(_)
            | ast::ExprKind::Unit => {}
        }
    }

    fn bind_pattern_vars(&mut self, pattern: &ast::Pattern) {
        let mut vars = Vec::new();
        collect_pattern_vars(pattern, Rewrite::Name, self.source, &mut vars);
        let mut seen = BTreeSet::new();
        for (name, span, fix) in vars {
            if seen.insert(name.clone()) {
                self.declare_binding(name, span, fix);
            }
        }
    }
}

/// Whether the binding at `name` is the field `x` in `let Point { x } = value;`, whose
/// value the parser writes as `expr`.
fn is_short_field(source: &str, expr: &ast::Expr, name: Span) -> bool {
    let ast::ExprKind::FieldAccess { base, .. } = &expr.kind else {
        return false;
    };
    let is_struct =
        matches!(&base.kind, ast::ExprKind::Var(of) if of.starts_with(STRUCT_LET_TMP_PREFIX));
    let before = source.get(..name.start).unwrap_or_default();
    is_struct && !before.trim_end().ends_with(':')
}

/// What another name for the variable of a pattern takes.
#[derive(Clone, Copy)]
enum Rewrite {
    Name,
    /// `P { x }` has the name of the field too.
    Field,
    /// `A(x) | B(x)` needs the same name in each part.
    Nothing,
}

type PatternVariable = (String, Span, Option<(Span, String)>);

fn collect_pattern_vars(
    pattern: &ast::Pattern,
    rewrite: Rewrite,
    source: &str,
    out: &mut Vec<PatternVariable>,
) {
    let inner = match rewrite {
        Rewrite::Nothing => Rewrite::Nothing,
        _ => Rewrite::Name,
    };
    match &pattern.kind {
        ast::PatternKind::Var(name) => {
            let place = match rewrite {
                Rewrite::Name => find_binding_name(source, pattern.span, name),
                _ => find_first_identifier_span(source, pattern.span, name),
            };
            let text = match rewrite {
                Rewrite::Name => Some(format!("_{name}")),
                Rewrite::Field => Some(format!("{name}: _{name}")),
                Rewrite::Nothing => None,
            };
            let fix = place.zip(text);
            out.push((name.clone(), pattern.span, fix));
        }
        ast::PatternKind::Or { patterns } => {
            for nested in patterns {
                collect_pattern_vars(nested, Rewrite::Nothing, source, out);
            }
        }
        ast::PatternKind::Variant { args, .. } => {
            for arg in args {
                collect_pattern_vars(arg, inner, source, out);
            }
        }
        ast::PatternKind::Struct { fields, .. } => {
            for field in fields {
                let before = source.get(..field.pattern.span.start).unwrap_or_default();
                let is_short = !before.trim_end().ends_with(':');
                let rewrite = match inner {
                    Rewrite::Name if is_short => Rewrite::Field,
                    other => other,
                };
                collect_pattern_vars(&field.pattern, rewrite, source, out);
            }
        }
        ast::PatternKind::Binding {
            name,
            pattern: nested,
        } => {
            let fix = match rewrite {
                Rewrite::Name => prefix_fix(source, pattern.span, name),
                Rewrite::Field | Rewrite::Nothing => None,
            };
            out.push((name.clone(), pattern.span, fix));
            collect_pattern_vars(nested, inner, source, out);
        }
        ast::PatternKind::Float(_)
        | ast::PatternKind::Range { .. }
        | ast::PatternKind::Wildcard
        | ast::PatternKind::Int(..)
        | ast::PatternKind::Char(_)
        | ast::PatternKind::String(_)
        | ast::PatternKind::Bool(_)
        | ast::PatternKind::Unit => {}
    }
}

/// `_name` for the name at the start of `span`.
fn prefix_fix(source: &str, span: Span, name: &str) -> Option<(Span, String)> {
    let place = find_first_identifier_span(source, span, name)?;
    Some((place, format!("_{name}")))
}

fn unused_import_fix_span(source: &str, import_span: Span) -> Option<Span> {
    let len = source.len();
    if import_span.start > import_span.end || import_span.end > len {
        return None;
    }
    let bytes = source.as_bytes();
    let mut end = import_span.end;

    while end < len && matches!(bytes[end], b' ' | b'\t') {
        end += 1;
    }
    if end < len && bytes[end] == b';' {
        end += 1;
    }
    while end < len && matches!(bytes[end], b' ' | b'\t') {
        end += 1;
    }
    if end + 1 < len && bytes[end] == b'\r' && bytes[end + 1] == b'\n' {
        end += 2;
    } else if end < len && bytes[end] == b'\n' {
        end += 1;
    }

    Some(Span::new(import_span.start, end))
}

/// The name in `let name`, `let mut name`, `for name in ..` or `name) = ..`, which is
/// how a tuple goes on after the start of the binding.
fn find_binding_name(source: &str, binding: Span, expected: &str) -> Option<Span> {
    let mut start = binding.start;
    for _ in 0..3 {
        let word = find_identifier_span(source, start, binding.end)?;
        match span_text(source, word)? {
            "let" | "mut" | "for" => start = word.end,
            name => return (name == expected).then_some(word),
        }
    }
    None
}

fn find_first_identifier_span(source: &str, span: Span, expected: &str) -> Option<Span> {
    let ident_span = find_identifier_span(source, span.start, span.end)?;
    if span_text(source, ident_span) == Some(expected) {
        Some(ident_span)
    } else {
        None
    }
}

fn find_identifier_span(source: &str, start: usize, end: usize) -> Option<Span> {
    if start > end || end > source.len() {
        return None;
    }
    let bytes = source.as_bytes();
    let mut idx = start;
    skip_whitespace(bytes, &mut idx, end);
    if idx >= end || !is_ident_start(bytes[idx]) {
        return None;
    }
    let ident_start = idx;
    idx += 1;
    while idx < end && is_ident_continue(bytes[idx]) {
        idx += 1;
    }
    Some(Span::new(ident_start, idx))
}

fn skip_whitespace(bytes: &[u8], idx: &mut usize, end: usize) {
    while *idx < end && matches!(bytes[*idx], b' ' | b'\t' | b'\n' | b'\r') {
        *idx += 1;
    }
}

fn is_ident_start(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphabetic()
}

fn is_ident_continue(byte: u8) -> bool {
    is_ident_start(byte) || byte.is_ascii_digit()
}

fn span_text(source: &str, span: Span) -> Option<&str> {
    if span.start > span.end || span.end > source.len() {
        return None;
    }
    if !source.is_char_boundary(span.start) || !source.is_char_boundary(span.end) {
        return None;
    }
    Some(&source[span.start..span.end])
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::analyze_unused_warnings;
    use crate::diagnostics::Diagnostic;
    use crate::driver::{run_frontend, FrontendOptions, FrontendOutput};

    fn frontend(files: &[(&str, &str)]) -> (tempfile::TempDir, FrontendOutput) {
        let dir = tempfile::tempdir().expect("folder");
        for (name, text) in files {
            let path = dir.path().join(name);
            fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            fs::write(path, text).expect("file");
        }
        let input = match files[0].0 {
            "liyana.toml" => dir.path().to_path_buf(),
            name => dir.path().join(name),
        };
        let front = run_frontend(&input).expect("program");
        (dir, front)
    }

    fn analyze_files(files: &[(&str, &str)]) -> Vec<Diagnostic> {
        let (_dir, front) = frontend(files);
        let errors: Vec<_> = front
            .diagnostics
            .iter()
            .filter(|it| it.is_error())
            .collect();
        assert!(errors.is_empty(), "{errors:#?}");
        let source = fs::read_to_string(&front.file).expect("source");
        let mut found = analyze_unused_warnings(&front, FrontendOptions::default(), &source);
        // `tests/unused_items_tests.rs` has the tests for the other files.
        found.retain(|it| it.spans.iter().all(|span| span.file == front.file));
        found
    }

    /// The messages without the fixed texts around the names.
    fn unused(files: &[(&str, &str)]) -> Vec<String> {
        let found = analyze_files(files).into_iter();
        let mut found: Vec<_> = found.map(|it| (it.spans[0].start, it.message)).collect();
        found.sort();
        let found = found.into_iter().map(|(_, message)| {
            let words = message.split_whitespace().filter(|it| *it != "unused");
            words
                .take(2)
                .collect::<Vec<_>>()
                .join(" ")
                .replace('\'', "")
        });
        found.collect()
    }

    /// `source` with all fixes, which is still a program without errors.
    fn fixed(source: &str) -> String {
        let mut edits: Vec<_> = analyze_files(&[("main.liy", source)])
            .into_iter()
            .flat_map(|it| it.suggested_fixes)
            .map(|fix| {
                (
                    fix.start.unwrap(),
                    fix.end.unwrap(),
                    fix.replacement.unwrap(),
                )
            })
            .collect();
        edits.sort();
        let mut text = source.to_string();
        for (start, end, new) in edits.iter().rev() {
            text.replace_range(*start..*end, new);
        }
        analyze_files(&[("main.liy", &text)]);
        text
    }

    #[test]
    fn detects_unused_import_function_and_variable_with_fixes() {
        let source = "module demo.main;\nimport std.io;\n\nfn helper() -> Int { 1 }\n\
                      fn dead() -> Int { 2 }\n\
                      fn main() -> Int { let scratch = helper(); 0 }\n";
        assert_eq!(
            unused(&[("main.liy", source)]),
            [
                "import std.io",
                "function demo.main.dead",
                "variable scratch"
            ]
        );
        let new = source.replace("import std.io;\n", "");
        let new = new.replace("let scratch", "let _scratch");
        assert_eq!(fixed(source), new);
    }

    #[test]
    fn a_trait_decides_the_parameters_of_its_methods() {
        let source = "module demo.main;\n\
                      trait Shape[T] {\n\
                      fn scaled(self: T, by: Int) -> Int;\n\
                      fn twice(self: T, unused: Int) -> Int { let gone = 1; self.scaled(2) }\n\
                      }\n\
                      fn main() -> Int { 0 }\n";
        let messages = analyze_files(&[("main.liy", source)]).into_iter();
        let mut messages: Vec<_> = messages.map(|it| it.message).collect();
        messages.sort();
        assert_eq!(
            messages,
            [
                "trait 'demo.main.Shape' is not used in reachable code",
                "unused variable 'gone'"
            ]
        );
    }

    #[test]
    fn a_file_without_a_module_has_only_the_imports_that_it_writes() {
        let source = "import std.io;\n\
                      fn main() -> Int effects { io } capabilities { io } { print_int(1); 0 }\n";
        assert_eq!(analyze_files(&[("main.liy", source)]), []);
    }

    #[test]
    fn a_default_body_can_use_a_function_and_an_import() {
        let shapes = "module a.shapes;\nimport a.kinds;\n\
                      pub trait Shape[T] { fn size(self: T) -> Int { 2 } }\n\
                      impl Shape[Room] { }\n";
        let kinds = "module a.kinds;\n\
                     pub struct Room { pub n: Int = 1 }\n\
                     pub fn room() -> Room { Room { n: 1 } }\n";
        // `Room` has a `default` function, which is behind the items of the program.
        for module in ["", "module demo.main;\n"] {
            let main = format!(
                "{module}import a.shapes;\nimport a.kinds;\nimport std.io;\n\
                 trait Half[T] {{ fn half(self: T) -> Int {{ helper() }} }}\n\
                 fn helper() -> Int {{ 1 }}\n\
                 fn dead() -> Int {{ 2 }}\n\
                 impl Half[Room] {{ }}\n\
                 fn main() -> Int {{ kinds.room().size() + kinds.room().half() }}\n"
            );
            let dead = match module {
                "" => "function dead",
                _ => "function demo.main.dead",
            };
            assert_eq!(
                unused(&[
                    ("main.liy", &main),
                    ("a/shapes.liy", shapes),
                    ("a/kinds.liy", kinds),
                ]),
                ["import std.io", dead],
                "{module}"
            );
        }
    }

    #[test]
    fn does_not_warn_when_symbols_are_used_or_intentionally_prefixed() {
        let source = "module demo.main;\nfn helper() -> Int { 1 }\n\
                      fn main() -> Int { let _scratch = helper(); _scratch }\n";
        assert_eq!(analyze_files(&[("main.liy", source)]), []);
    }

    #[test]
    fn an_import_can_be_used_in_every_place_with_a_name() {
        let a = "module a.util;\n\
            pub struct Id { pub n: Int }\n\
            pub enum Mode { On, Off }\n\
            pub trait Size[T] { fn size(self: T) -> Int; }\n\
            impl Id { pub fn next(self) -> Int { self.n + 1 } }\n\
            const LIMIT: Int = 4;\n\
            type Count = Int;\n\
            pub fn make(n: Int) -> Id { Id { n: n } }\n\
            pub fn wide(n: Int) -> Int { n }\n";
        // Uses the types of `a.util` without a name for them.
        let c = "module c.more;\nimport a.util;\n\
                 pub fn first() -> Id { util.make(1) }\n\
                 pub fn mode() -> Mode { On }\n";
        for (used, body) in [
            (true, "fn main() -> Int { util.make(1).n }"),
            (true, "fn main() -> Int { a.util.make(1).n }"),
            (true, "fn main() -> Int { wide(1) }"),
            (true, "fn main() -> Int { let f: Fn(Int) -> Int = wide; f(1) }"),
            (true, "fn main() -> Int { util.LIMIT }"),
            (true, "fn main() -> Int { a.util.LIMIT }"),
            (true, "fn main() -> Int { LIMIT }"),
            (true, "fn main() -> Int { let n: util.Count = 1; n }"),
            (true, "fn main() -> Int { 1u8 as a.util.Count }"),
            (true, "fn main() -> Int { 1u8 as Count }"),
            (true, "fn main() -> Int { let x: a.util.Id = more.first(); x.n }"),
            (true, "fn main() -> Int { more.first().next() }"),
            (true, "fn main() -> Int { let Id { n } = more.first(); n }"),
            (true, "fn main() -> Int { match more.mode() { On => 1, _ => 0 } }"),
            (true, "fn main() -> Int { match more.mode() { Mode::On => 1, _ => 0 } }"),
            (true, "fn main() -> Int { if more.mode() == more.mode() { 1 } else { 0 } }\n\
                    impl Eq[Mode] { fn eq(self: Mode, other: Mode) -> Bool { true } }"),
            (true, "struct Room { n: Int }\n\
                    impl Size[Room] { fn size(self: Room) -> Int { self.n } }\n\
                    fn main() -> Int { Room { n: 1 }.size() }"),
            (true, "fn all[T: Size](x: T) -> Int { x.size() }\nfn main() -> Int { 0 }"),
            (true, "trait Room[T]: Size { fn wide(self: T) -> Int; }\nfn main() -> Int { 0 }"),
            (true, "trait Room[T]: a.util.Size { fn wide(self: T) -> Int; }\nfn main() -> Int { 0 }"),
            (true, "trait Room[T: Size] { fn wide(self: T) -> Int; }\nfn main() -> Int { 0 }"),
            (true, "trait To[T, U] { fn to(self: T) -> U; }\n\
                    trait ToId[T]: To[T, Id];\nfn main() -> Int { 0 }"),
            (true, "fn main() -> Int requires LIMIT > 1 { 0 }"),
            (true, "const MORE: Int = LIMIT + 1;\nfn main() -> Int { 0 }"),
            (true, "struct Room { n: Int = LIMIT }\nfn main() -> Int { 0 }"),
            (false, "fn main() -> Int { more.first().n }"),
            (false, "fn wide(n: Int) -> Int { n }\nfn main() -> Int { wide(more.first().n) }"),
            // A comment and a string are not a use.
            (false, "// util.make\nfn main() -> Int { let s = \"util.LIMIT\"; if s == \"\" { 1 } else { 0 } }"),
        ] {
            let mut head = "module app.main;\nimport a.util;\n".to_string();
            if body.contains("more.") {
                head += "import c.more;\n";
            }
            if body.contains("impl Eq") {
                head += "import std.traits;\n";
            }
            let main = format!("{head}{body}\n");
            let found = unused(&[
                ("liyana.toml", "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n"),
                ("src/main.liy", &main),
                ("src/a/util.liy", a),
                ("src/c/more.liy", c),
            ]);
            let imports: Vec<_> = found.iter().filter(|it| it.starts_with("import")).collect();
            match used {
                true => assert!(imports.is_empty(), "{body}: {imports:?}"),
                false => assert_eq!(imports, ["import a.util"], "{body}"),
            }
        }
    }

    #[test]
    fn an_import_can_be_used_by_syntax_without_a_name() {
        // `more` gives the values, so `main` does not name their modules.
        let more = "module more;\nimport std.vec;\nimport std.map;\nimport std.range;\n\
                    import std.string;\nimport std.bytes;\n\
                    pub fn list() -> Vec[Int] { [1, 2] }\n\
                    pub fn table() -> Map[Int, Int] { map.insert(map.new_map(), 0, 1) }\n";
        for (module, body) in [
            ("std.vec", "let n = [1, 2]; 0"),
            ("std.vec", "let n = more.list(); n[0]"),
            ("std.vec", "more.list().len()"),
            ("std.map", "let n = more.table(); n[0]"),
            ("std.range", "let n = 1..3; 0"),
            ("std.traits", "if 1.debug() == \"1\" { 1 } else { 0 }"),
        ] {
            let main = format!(
                "module app.main;\nimport more;\nimport {module};\n\
                 fn main() -> Int {{ {body} }}\n"
            );
            let main = match body.contains("more.") {
                true => main,
                false => main.replace("import more;\n", ""),
            };
            let found = unused(&[
                (
                    "liyana.toml",
                    "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n",
                ),
                ("src/main.liy", &main),
                ("src/more.liy", more),
            ]);
            assert!(
                !found.iter().any(|it| it.starts_with("import")),
                "{body}: {found:?}"
            );
        }
    }

    #[test]
    fn a_function_can_be_used_without_a_call() {
        let source = "module app.main;\n\
             struct Id { n: Int }\n\
             fn from_method() -> Int { 1 }\n\
             impl Id { fn get(self) -> Int { self.n + from_method() } }\n\
             fn twice(n: Int) -> Int { n * 2 }\n\
             fn apply(f: Fn(Int) -> Int, n: Int) -> Int { f(n) }\n\
             #[test]\nfn checks() -> () { let _ = helper(); }\n\
             fn helper() -> Int { 1 }\n\
             fn dead() -> Int { also_dead() }\n\
             fn also_dead() -> Int { dead_loop() }\n\
             fn dead_loop() -> Int { also_dead() }\n\
             pub fn unused_too() -> Int { 1 }\n\
             fn main() -> Int { apply(twice, Id { n: 1 }.get()) }\n";
        assert_eq!(
            unused(&[("main.liy", source)]),
            [
                "function app.main.dead",
                "function app.main.also_dead",
                "function app.main.dead_loop",
                "function app.main.unused_too",
            ]
        );
        let library = source.replace("fn main() -> Int {", "fn start() -> Int {");
        let found = analyze_files(&[("lib.liy", &library)]);
        let messages: Vec<_> = found.iter().map(|it| it.message.as_str()).collect();
        assert!(messages.contains(&"function 'app.main.start' is never called"));
        assert!(
            !messages.iter().any(|it| it.contains("unused_too")),
            "{messages:?}"
        );
    }

    #[test]
    fn a_fix_for_a_variable_keeps_the_program() {
        let source = "module app.main;\n\
             struct P { x: Int, y: Int }\n\
             enum E { A(Int), B(Int), C(P) }\n\
             newtype Id = Int;\n\
             struct Two(Id, P);\n\
             fn parts(t: Two, e: E) -> Int {\n\
             \x20   let Id(one) = Id(1);\n\
             \x20   let Two(Id(two), P { x, y }): Two = t;\n\
             \x20   let C(P { x: three, .. }) = e else { return 1; };\n\
             \x20   y\n\
             }\n\
             trait Area[T] { fn area(self: T, scale: Int) -> Int; }\n\
             impl Area[P] { fn area(self: P, scale: Int) -> Int { 1 } }\n\
             fn labelled(count: Int, plain: Int) -> Int { 1 }\n\
             fn field(p: P) -> Int { match p { P { x, y: high } => 1 } }\n\
             fn inner(e: E) -> Int { match e { A(n) | B(n) => 1, C(P { x, y }) => x } }\n\
             fn main() -> Int {\n\
             \x20   let f = |a: Int, b: Int| -> Int { a };\n\
             \x20   for i in 0..2 { let _ = f(1, 2); };\n\
             \x20   let p = P { x: 1, y: 2 };\n\
             \x20   labelled(count: 1, plain: field(p)) + inner(A(1)) + p.area(2)\n\
             \x20       + parts(Two(Id(1), p), A(1))\n\
             }\n";
        let new = fixed(source);
        for (line, expected) in [
            ("impl Area[P]", "area(self: P, scale: Int)"),
            ("    for", "for _i in 0..2"),
            ("fn labelled", "(count: Int, plain: Int)"),
            ("fn field", "P { x: _x, y: _high }"),
            ("fn inner", "A(n) | B(n) => 1, C(P { x, y: _y }) => x"),
            ("    let f", "|a: Int, _b: Int|"),
            ("    let Id", "let Id(_one) = Id(1);"),
            ("    let Two", "let Two(Id(_two), P { x: _x, y }): Two"),
            ("    let C", "let C(P { x: _three, .. }) = e else"),
        ] {
            let found = new.lines().find(|it| it.starts_with(line)).expect("line");
            assert!(found.contains(expected), "{found}");
        }
        assert!(!new.contains("_self"), "{new}");
    }

    #[test]
    fn a_program_with_errors_has_no_warnings() {
        let source = "module app.main;\nimport std.io;\nfn main() -> Int { nope(1) }\n";
        let (_dir, front) = frontend(&[("main.liy", source)]);
        let options = FrontendOptions::default();
        assert_eq!(analyze_unused_warnings(&front, options, source), []);
    }
}
