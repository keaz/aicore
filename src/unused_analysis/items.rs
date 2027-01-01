//! The imports, functions, methods, constants and types that no program of a package uses.
//!
//! [`PackageItems`] collects what the programs of a package use, and says at the end what
//! none of them does. A file that was not checked, such as a test in another folder, can only
//! add uses: each name in it counts as one.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::{
    is_library, is_main, modules_of, unused_capabilities, unused_effects, unused_import_fix_span,
    variables, Node, Uses,
};
use crate::ast::{self, decode_internal_const, decode_internal_type_alias, Visibility};
use crate::diagnostics::{Confidence, Diagnostic, SuggestedFix};
use crate::driver::{has_errors, run_frontend_with_sources, FrontendOptions, FrontendOutput};
use crate::lexer::{lex, tokens_in_template, TokenKind};
use crate::machine_paths::canonical_machine_path_buf;
use crate::package_loader::{resolve_entry_path, Sources, ON_DISK};
use crate::package_workflow::{collect_project_sources, workspace_build_plan};
use crate::parser;
use crate::project_files::ProjectFile;
use crate::project_root::find_manifest_root;
use crate::span::Span;
use crate::type_names::is_std;
use crate::typecheck::ROOT_MODULE;

const UNUSED_IMPORT_CODE: &str = "E6004";
const UNUSED_ITEM_CODE: &str = "E6005";

/// The file of an item or a method, and where it starts.
type Place = (String, usize);

/// What the programs of a package, or of the packages of a workspace, declare and use.
#[derive(Default)]
pub struct PackageItems {
    /// The folders with a `liyana.toml`, and whether the main file there has a `main` function.
    packages: BTreeMap<PathBuf, bool>,
    items: BTreeMap<Place, Item>,
    /// What something outside of the program can use.
    roots: BTreeSet<Place>,
    uses: BTreeMap<Place, BTreeSet<Place>>,
    /// Each `impl` of a trait, with the trait and the type that have to be used for it.
    impls: BTreeMap<Place, Vec<Place>>,
    /// The unused imports of each file.
    imports: BTreeMap<String, Vec<Import>>,
    /// The files of the programs without errors.
    checked: BTreeSet<PathBuf>,
}

/// An item that gets a warning when nothing uses it.
struct Item {
    name: String,
    /// The type of a method.
    owner: Option<Place>,
    warning: Diagnostic,
}

#[derive(Clone)]
struct Import {
    path: String,
    span: Span,
    /// The text to remove.
    place: Span,
}

impl PackageItems {
    /// Adds a program, and returns the warnings for the effects, the capabilities and the
    /// variables of its entry file. `source` is the text of this file. A program with errors
    /// gives nothing, because an error can hide a use.
    pub fn add(
        &mut self,
        front: &FrontendOutput,
        options: FrontendOptions,
        source: &str,
    ) -> Vec<Diagnostic> {
        if has_errors(&front.diagnostics) {
            return Vec::new();
        }
        let modules = modules_of(front);
        let mut uses = Uses::collect(front, &modules);
        self.add_items(front, &mut uses);
        self.add_imports(front, options, source, &mut uses);
        uses.names.enter_entry();
        let mut diagnostics = unused_effects(front, &uses);
        diagnostics.extend(unused_capabilities(front, &uses, source));
        diagnostics.extend(variables(front, &uses, source));
        diagnostics
    }

    /// The warnings for the imports and the items that nothing uses, one for each.
    pub fn warnings(mut self) -> Vec<Diagnostic> {
        let names = self.names_in_other_files();
        let named = self.items.iter().filter(|(_, it)| names.contains(&it.name));
        self.roots.extend(named.map(|(place, _)| place.clone()));

        let mut reached = BTreeSet::new();
        let mut open: Vec<Place> = self.roots.into_iter().collect();
        while !open.is_empty() {
            while let Some(place) = open.pop() {
                if let Some(used) = self.uses.get(&place).filter(|_| !reached.contains(&place)) {
                    open.extend(used.iter().cloned());
                }
                reached.insert(place);
            }
            let is_used = |needs: &[Place]| needs.iter().all(|it| reached.contains(it));
            let impls = self.impls.iter();
            let impls = impls.filter(|(place, needs)| !reached.contains(place) && is_used(needs));
            open.extend(impls.map(|(place, _)| place.clone()));
        }

        let imports = self.imports.into_iter();
        let imports = imports.flat_map(|(file, unused)| {
            let warnings = unused.into_iter().map(move |it| it.warning(&file));
            warnings.collect::<Vec<_>>()
        });
        // The warning for a type stands for its methods too.
        let is_of_unused =
            |item: &Item| item.owner.as_ref().is_some_and(|it| !reached.contains(it));
        let items = self.items.into_iter();
        let items = items.filter(|(place, item)| !reached.contains(place) && !is_of_unused(item));
        imports.chain(items.map(|(_, item)| item.warning)).collect()
    }

    fn add_items(&mut self, front: &FrontendOutput, uses: &mut Uses) {
        let entry = uses.names.module().to_string();
        let root =
            find_manifest_root(Path::new(&front.file)).map(|it| canonical_machine_path_buf(&it));
        let has_main = root.map(|root| {
            let has_main = || has_main(&root);
            *self.packages.entry(root.clone()).or_insert_with(has_main)
        });
        let is_library = is_library(front, uses);
        let modules: Vec<String> = (0..front.ast.items.len())
            .map(|index| uses.names.module_of(index))
            .collect();
        let place_of = |(index, method): Node| {
            let item = &front.ast.items[index];
            let span = match method {
                Some(method) => item.functions()[method].span,
                None => item.span(),
            };
            let file = file_of(front, &modules[index], &entry)?;
            (!is_std(&modules[index])).then(|| (file.to_string(), span.start))
        };
        for (from, to) in &uses.of_items {
            if let Some(from) = place_of(*from) {
                let to = to.iter().filter_map(|it| place_of(*it));
                self.uses.entry(from).or_default().extend(to);
            }
        }

        let payloads = payloads_of_variants(front, &modules);
        for (index, item) in front.ast.items.iter().enumerate() {
            let module = &modules[index];
            let Some(place) = place_of((index, None)) else {
                continue;
            };
            if let ast::Item::Impl(def) = item {
                if !def.is_inherent {
                    let needs = uses.needs_of_impl(index, def);
                    let needs = needs.into_iter().filter_map(&place_of).collect();
                    self.impls.insert(place, needs);
                    continue;
                }
            }
            if !is_own(front, module, &entry) {
                continue;
            }
            self.checked.insert(PathBuf::from(&place.0));

            // Whether code outside of these programs can use what is `pub`. Constants and
            // aliases have no `pub`: each module that imports theirs can use them.
            let is_open = match has_main {
                Some(has_main) => !has_main,
                None => *module != entry || is_library,
            };
            let is_open_to = |visibility: Visibility| match visibility {
                Visibility::Public => is_open,
                Visibility::Crate => is_open && has_main.is_none(),
                Visibility::Private => false,
            };
            let mut add = |place: Place, found: Found, owner: Option<Place>| {
                if found.is_root {
                    self.roots.insert(place.clone());
                }
                let shown = match module.as_str() {
                    ROOT_MODULE => found.shown,
                    _ => format!("{module}.{}", found.shown),
                };
                let is_program = has_main.unwrap_or(false) || !is_library;
                let warning = warning(found.kind, &shown, is_program, &place.0, found.span);
                let name = found.name;
                let item = Item {
                    name,
                    owner,
                    warning,
                };
                self.items.entry(place).or_insert(item);
            };
            match item {
                ast::Item::Impl(def) => {
                    let types = uses.types_of_impl(index, def);
                    let owner = match types[..] {
                        [one] => place_of((one, None)),
                        _ => None,
                    };
                    for (method, func) in def.methods.iter().enumerate() {
                        let at = (index, Some(method));
                        let known = uses.functions.values();
                        let is_known = { known }.any(|it| (it.item, it.method) == at);
                        let found = Found {
                            kind: if func.is_const { "constant" } else { "method" },
                            name: func.name.clone(),
                            shown: format!("{}.{}", def.trait_name, func.name),
                            is_root: !is_known
                                || !func.attrs.is_empty()
                                || is_open_to(func.visibility),
                            span: func.span,
                        };
                        if let Some(place) = place_of(at) {
                            add(place, found, owner.clone());
                        }
                    }
                }
                ast::Item::Struct(def) if payloads.contains(&(module, def.name.clone())) => {}
                _ => {
                    let found = Found::of_item(item, is_open, is_open_to);
                    if let Some(found) = found {
                        add(place, found, None);
                    }
                }
            }
        }
    }

    /// The imports that the files of the package do not need in this program. An import that
    /// another program needs stays out of the warnings.
    fn add_imports(
        &mut self,
        front: &FrontendOutput,
        options: FrontendOptions,
        source: &str,
        uses: &mut Uses,
    ) {
        let entry = uses.names.module().to_string();
        let modules = front.resolution.module_imports.keys().chain([&entry]);
        let modules: BTreeSet<&String> = modules
            .filter(|module| is_own(front, module, &entry))
            .collect();
        for module in modules {
            let Some(file) = file_of(front, module, &entry) else {
                continue;
            };
            self.checked.insert(PathBuf::from(file));
            let known = self.imports.get(file);
            if known.is_some_and(Vec::is_empty) {
                continue;
            }
            let text = match *module == entry {
                true => source.to_string(),
                false => fs::read_to_string(file).unwrap_or_default(),
            };
            uses.names.enter(module.clone());
            let mut unused = unnamed_imports(uses, &text, file);
            if let Some(known) = known {
                unused.retain(|it| known.iter().any(|known| known.span == it.span));
            }
            let program = Program {
                front,
                options,
                file,
                text: &text,
            };
            self.imports
                .insert(file.to_string(), program.not_needed(unused));
        }
    }

    /// The names in the files of the packages, and of the other packages of their workspace,
    /// that are in no program without errors.
    fn names_in_other_files(&self) -> BTreeSet<String> {
        let mut files = Vec::new();
        for root in self.packages.keys() {
            for root in folders_of_workspace(root) {
                // A folder that cannot be read has no code that uses something.
                let _ = collect_project_sources(&root, &mut files);
            }
        }
        let files: BTreeSet<_> = files
            .iter()
            .map(|it| canonical_machine_path_buf(it))
            .collect();
        let others = files.difference(&self.checked);
        let mut names = BTreeSet::new();
        for file in others {
            add_names(&fs::read_to_string(file).unwrap_or_default(), &mut names);
        }
        names
    }
}

/// What the warning for an item says about it.
struct Found {
    kind: &'static str,
    name: String,
    shown: String,
    is_root: bool,
    span: Span,
}

impl Found {
    fn of_item(
        item: &ast::Item,
        is_open: bool,
        is_open_to: impl Fn(Visibility) -> bool,
    ) -> Option<Self> {
        let (kind, name, is_root) = match item {
            ast::Item::Function(func) => {
                if let Some(name) = decode_internal_const(&func.name) {
                    ("constant", name, is_open)
                } else if let Some(name) = decode_internal_type_alias(&func.name) {
                    ("type", name, is_open)
                } else {
                    // Something else than the program can call a function with an attribute,
                    // for example `#[test]`.
                    let is_root = is_main(item)
                        || !func.attrs.is_empty()
                        || func.is_extern
                        || func.is_intrinsic
                        || is_open_to(func.visibility);
                    ("function", func.name.as_str(), is_root)
                }
            }
            ast::Item::Struct(def) => {
                let kind = match def.shape {
                    ast::StructShape::Newtype | ast::StructShape::Refined => "type",
                    _ => "struct",
                };
                (kind, def.name.as_str(), is_open_to(def.visibility))
            }
            ast::Item::Enum(def) => ("enum", def.name.as_str(), is_open_to(def.visibility)),
            ast::Item::Trait(def) => ("trait", def.name.as_str(), is_open_to(def.visibility)),
            ast::Item::Impl(_) | ast::Item::Effect(_) => return None,
        };
        Some(Self {
            kind,
            name: name.to_string(),
            shown: name.to_string(),
            is_root,
            span: item.span(),
        })
    }
}

fn warning(kind: &str, name: &str, is_program: bool, file: &str, span: Span) -> Diagnostic {
    let is_code = matches!(kind, "function" | "method");
    let (what, help) = match (is_code, is_program) {
        (true, true) => (
            "is unreachable from entrypoint",
            format!("remove the {kind} or invoke it from reachable code"),
        ),
        (true, false) => (
            "is never called",
            format!("remove the {kind} or invoke it from live code paths"),
        ),
        (false, _) => (
            "is not used in reachable code",
            format!("remove the {kind} or use it there"),
        ),
    };
    let message = format!("{kind} '{name}' {what}");
    Diagnostic::warning(UNUSED_ITEM_CODE, message, file, span).with_help(help)
}

impl Import {
    fn warning(self, file: &str) -> Diagnostic {
        let path = &self.path;
        let message = format!("unused import '{path}'");
        Diagnostic::warning(UNUSED_IMPORT_CODE, message, file, self.span)
            .with_help("remove the import or use a symbol from that module")
            .with_fix(SuggestedFix {
                message: format!("remove unused import '{path}'"),
                replacement: Some(String::new()),
                start: Some(self.place.start),
                end: Some(self.place.end),
                confidence: Confidence::Certain,
            })
    }
}

/// The imports in `text`, the file of the current module, whose modules no name there needs.
fn unnamed_imports(uses: &Uses, text: &str, file: &str) -> Vec<Import> {
    let Some(written) = parser::parse(text, file).0 else {
        return Vec::new();
    };
    let used = uses.modules.get(uses.names.module());
    let is_used = |path: &String| {
        used.is_some_and(|used| used.contains(path))
            || uses.with_impls.contains(path)
            || !uses.names.has_module(path)
    };
    let imports = written.imports.iter().filter_map(|import| {
        let path = import.path.join(".");
        let place = unused_import_fix_span(text, import.span)?;
        let span = import.span;
        (!is_used(&path)).then_some(Import { path, span, place })
    });
    imports.collect()
}

/// A program, and the file of it whose imports are in question.
struct Program<'a> {
    front: &'a FrontendOutput,
    options: FrontendOptions,
    file: &'a str,
    text: &'a str,
}

impl Program<'_> {
    /// The ones of `imports` that the program does not need together.
    fn not_needed(&self, imports: Vec<Import>) -> Vec<Import> {
        if self.compiles_without(&imports) {
            return imports;
        }
        let mut unused = Vec::new();
        for import in imports {
            unused.push(import);
            if !self.compiles_without(&unused) {
                unused.pop();
            }
        }
        unused
    }

    /// Whether the program still has no errors without these imports, and also the file for
    /// itself. Syntax such as `[1, 2]`, `v[0]` or `1..3`, and the methods of the core traits,
    /// need an import that no name shows.
    fn compiles_without(&self, imports: &[Import]) -> bool {
        if imports.is_empty() {
            return true;
        }
        let mut text = self.text.to_string();
        for import in imports.iter().rev() {
            text.replace_range(import.place.start..import.place.end, "");
        }
        let sources = Sources::from([(canonical_machine_path_buf(Path::new(self.file)), text)]);
        let programs = BTreeSet::from([self.file, self.front.file.as_str()]);
        programs.into_iter().all(|file| {
            run_frontend_with_sources(Path::new(file), self.options, &sources)
                .is_ok_and(|front| !has_errors(&front.diagnostics))
        })
    }
}

/// Whether `module` belongs to the package of the entry file.
fn is_own(front: &FrontendOutput, module: &str, entry: &str) -> bool {
    let packages = &front.resolution.module_packages;
    module == entry || !is_std(module) && packages.get(module) == packages.get(entry)
}

fn file_of<'a>(front: &'a FrontendOutput, module: &str, entry: &str) -> Option<&'a str> {
    match module == entry {
        true => Some(&front.file),
        false => front.module_files.get(module).map(String::as_str),
    }
}

/// The structs that the parser makes for variants with fields, `Circle { radius: Int }`.
fn payloads_of_variants<'a>(
    front: &FrontendOutput,
    modules: &'a [String],
) -> BTreeSet<(&'a String, String)> {
    let mut payloads = BTreeSet::new();
    for (item, module) in front.ast.items.iter().zip(modules) {
        if let ast::Item::Enum(def) = item {
            let names = def.variants.iter().map(|it| &it.name);
            let names = names.map(|it| ast::struct_variant_payload_name(&def.name, it));
            payloads.extend(names.map(|it| (module, it)));
        }
    }
    payloads
}

/// Whether the main file of the package in the folder `root` has a `main` function.
fn has_main(root: &Path) -> bool {
    let source = resolve_entry_path(root, &ON_DISK).ok();
    let source = source.and_then(|file| fs::read_to_string(file).ok());
    let program = source.and_then(|source| parser::parse(&source, "").0);
    program.is_some_and(|program| program.items.iter().any(is_main))
}

/// The folder of a package and those of the other packages of its workspace.
fn folders_of_workspace(root: &Path) -> Vec<PathBuf> {
    let workspace = root
        .ancestors()
        .find(|it| ProjectFile::Workspace.find(it).is_some());
    let Some(workspace) = workspace else {
        return vec![root.to_path_buf()];
    };
    match workspace_build_plan(workspace) {
        Ok(Some(plan)) => {
            let members = plan.members.into_iter().map(|it| it.root);
            members.chain([root.to_path_buf()]).collect()
        }
        // In doubt, all packages there belong to it.
        _ => vec![workspace.to_path_buf()],
    }
}

/// Adds the names in the code of `source`.
fn add_names(source: &str, names: &mut BTreeSet<String>) {
    let (tokens, errors) = lex(source, "");
    if !errors.is_empty() {
        let is_name = |c: char| c == '_' || c.is_alphanumeric();
        names.extend(source.split(|c| !is_name(c)).map(str::to_string));
        return;
    }
    for token in tokens {
        for token in tokens_in_template(source, &token)
            .into_iter()
            .chain([token])
        {
            if let TokenKind::Ident(name) = token.kind {
                names.insert(name);
            }
        }
    }
}
