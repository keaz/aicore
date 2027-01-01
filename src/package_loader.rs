use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::ast;
use crate::diagnostics::{Diagnostic, DiagnosticError};
use crate::impl_heads;
use crate::lexer;
use crate::machine_paths;
use crate::package_workflow::{
    is_hidden, read_manifest, resolve_dependency_context, PackageOptions,
};
use crate::parser;
use crate::project_files::ProjectFile;
use crate::project_root::{find_project_root, project_dir};
use crate::source_files::{self, is_source, with_other_ending};
use crate::span::Span;
use crate::std_policy::help_for_removed_module;
use crate::toolchain;
use crate::type_names;

mod request;
mod revisions;
pub use request::LoadRequest;
use request::{Context, ParsedFiles};
pub(crate) use revisions::SyntaxCache;

const ROOT_MODULE: &str = "<root>";

#[derive(Debug, Clone, Default)]
pub struct PackageLoadResult {
    pub program: Option<ast::Program>,
    pub diagnostics: Vec<Diagnostic>,
    pub module_order: Vec<Vec<String>>,
    pub parsed_module_count: usize,
    pub item_modules: Vec<Option<Vec<String>>>,
    pub module_imports: BTreeMap<String, BTreeSet<String>>,
    pub module_files: BTreeMap<String, String>,
    /// The package each loaded non-std module belongs to: a dependency
    /// package when its file lies under that dependency's root (the deepest
    /// root wins), otherwise the package of the project root. Values are
    /// package names, unique per package root. Std modules are not listed:
    /// they are exempt from `pub(crate)` package boundaries.
    pub module_packages: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct LoadOptions {
    pub offline: bool,
}

pub fn load_entry(input: &Path) -> anyhow::Result<PackageLoadResult> {
    load_entry_with_options(input, LoadOptions::default())
}

pub fn load_entry_with_options(
    input: &Path,
    options: LoadOptions,
) -> anyhow::Result<PackageLoadResult> {
    load_entry_with_sources(input, options, &ON_DISK)
}

/// The text of files that differs from the one on disk, by the canonical path of
/// each file. An editor has it for the files that are not saved.
pub type Sources = BTreeMap<PathBuf, String>;

/// Every file as it is on disk.
pub static ON_DISK: Sources = Sources::new();

/// The text of `file` for the compiler.
pub fn source_text(open: &Sources, file: &str) -> Option<String> {
    match open.get(Path::new(file)) {
        Some(source) => Some(source.clone()),
        None => fs::read_to_string(file).ok(),
    }
}

/// Like [`load_entry_with_options`], with the text of `sources` for its files.
///
/// An error in the manifest or the lockfile gives a result with only this
/// diagnostic, because the files of the program are not known then.
pub fn load_entry_with_sources(
    input: &Path,
    options: LoadOptions,
    sources: &Sources,
) -> anyhow::Result<PackageLoadResult> {
    LoadRequest::single(sources).load_entry(input, options)
}

impl LoadRequest<'_> {
    /// Like [load_entry_with_sources], with this request's source snapshot.
    pub fn load_entry(
        &mut self,
        input: &Path,
        options: LoadOptions,
    ) -> anyhow::Result<PackageLoadResult> {
        match self.load(input, options) {
            Err(err) => match err.downcast::<DiagnosticError>() {
                Ok(DiagnosticError(diagnostic)) => Ok(PackageLoadResult {
                    diagnostics: vec![*diagnostic],
                    ..PackageLoadResult::default()
                }),
                Err(err) => Err(err),
            },
            loaded => loaded,
        }
    }
}

/// Checks that the file or the folder that a command got is there.
pub fn check_input(input: &Path) -> Result<(), DiagnosticError> {
    if input.exists() {
        return Ok(());
    }
    let shown = input.to_string_lossy();
    let message = format!("there is no file or folder `{shown}`");
    let error = Diagnostic::error("E2131", message, &shown, Span::new(0, 0));
    let there = with_other_ending(input).filter(|other| other.exists());
    let help = match there {
        Some(other) => format!("`{}` is there: name this file", other.display()),
        None if input.is_relative() => {
            "the path is relative to the folder in which `liyana` runs".to_string()
        }
        None => return Err(error.into()),
    };
    Err(error.with_help(help).into())
}

/// Whether a file is on the disk, or has a text before it is written.
pub(crate) fn is_there(file: &Path, sources: &Sources) -> bool {
    file.is_file() || sources.contains_key(&canonical_or_self(file.to_path_buf()))
}

/// The error for an `input` without the file of its program.
fn missing_program(input: &Path) -> DiagnosticError {
    if let Err(error) = check_input(input) {
        return error;
    }
    let default = source_files::MAIN_FILES[0];
    let manifest = read_manifest(input).ok().flatten();
    let (file, message, help) = if let Some(manifest) = manifest {
        let main = manifest.main.as_deref().unwrap_or(default);
        let other = with_other_ending(Path::new(main));
        let other = other.filter(|other| input.join(other).is_file());
        let help = match other {
            Some(other) => {
                let other = machine_paths::normalize_separators_path(&other);
                format!("`{other}` is there: write `main = \"{other}\"` in `[package]`")
            }
            None => format!(
                "`main` in `[package]` names the file of the program; `{default}` is the default"
            ),
        };
        let message = format!("the package has no file `{main}`");
        (ProjectFile::Manifest.path_in(input), message, help)
    } else {
        let message = format!(
            "there is no program in `{}`: it has no `liyana.toml` and no `{default}`",
            input.display()
        );
        let help = format!(
            "name a file with the ending `.{}`, or start a project with `liyana init`",
            source_files::ENDINGS[0]
        );
        (input.to_path_buf(), message, help)
    };
    Diagnostic::error("E2131", message, &file.to_string_lossy(), Span::new(0, 0))
        .with_help(help)
        .into()
}

/// The error for a file that is there with both endings, at the start of the old one.
fn error_of_two(new: &str, old: &str) -> Diagnostic {
    let message = format!("`{new}` and `{old}` are one file with two endings");
    let help = format!(
        "delete the one that is out of date, or give one of them another name; `.{}` is the \
         ending of new files",
        source_files::ENDINGS[0]
    );
    Diagnostic::error("E2105", message, old, Span::new(0, 0)).with_help(help)
}

#[derive(Debug, Clone)]
struct ParsedModule {
    program: Option<ast::Program>,
    diagnostics: Vec<Diagnostic>,
    /// The text has a name of one of the [`COLLECTIONS`].
    names_collections: bool,
}

const ITERATOR_MODULE: &str = "std.iterator";

/// The modules that `std.iterator` imports only for its functions and `impl` blocks
/// about their types.
const COLLECTIONS: [(&str, &str); 3] = [
    ("std.map", "Map"),
    ("std.set", "Set"),
    ("std.deque", "Deque"),
];

/// The program, the module of each item, the imports of each module, and the two
/// maps from a module to its file and to its package.
type MergedProgram = (
    Option<ast::Program>,
    Vec<Option<Vec<String>>>,
    BTreeMap<String, BTreeSet<String>>,
    BTreeMap<String, String>,
    BTreeMap<String, String>,
);

struct Loader<'a> {
    sources: &'a Sources,
    project_root: PathBuf,
    entry_path: PathBuf,
    context: &'a Context,
    shared: Option<&'a mut ParsedFiles>,
    history: Option<&'a mut SyntaxCache>,
    parse_cache: ParsedFiles,
    /// `std.iterator` as in its file, while `parse_cache` has it without its parts about
    /// the [`COLLECTIONS`].
    whole_iterator: Option<(PathBuf, Rc<ParsedModule>)>,
    /// The program needs all parts of `std.iterator`.
    needs_whole_iterator: bool,
    module_index: BTreeMap<String, PathBuf>,
    /// The files of the modules of `std` that the program imports.
    std_files: BTreeMap<Vec<String>, PathBuf>,
    module_path_by_file: BTreeMap<PathBuf, Vec<String>>,
    // Later declarations of an already indexed module name. Reported as E2105
    // only when that module is actually imported or visited.
    duplicate_modules: BTreeMap<String, Vec<(PathBuf, Span)>>,
    reported_duplicates: BTreeSet<String>,
    // The project root is scanned lazily, the first time an import cannot be
    // resolved from dependencies, std, or the conventional module path.
    project_indexed: bool,
    diagnostics: Vec<Diagnostic>,
    /// A package is not there, and `diagnostics` says why. Its modules need no error.
    is_incomplete: bool,
    visiting: Vec<PathBuf>,
    visited: BTreeSet<PathBuf>,
    ordered: Vec<PathBuf>,
    reported_cycles: BTreeSet<String>,
}

impl<'a> Loader<'a> {
    fn new(
        project_root: PathBuf,
        entry_path: PathBuf,
        context: &'a Context,
        sources: &'a Sources,
        shared: Option<&'a mut ParsedFiles>,
        history: Option<&'a mut SyntaxCache>,
    ) -> Self {
        Self {
            sources,
            project_root,
            entry_path: canonical_or_self(entry_path),
            context,
            shared,
            history,
            parse_cache: BTreeMap::new(),
            whole_iterator: None,
            needs_whole_iterator: false,
            module_index: BTreeMap::new(),
            std_files: BTreeMap::new(),
            module_path_by_file: BTreeMap::new(),
            duplicate_modules: BTreeMap::new(),
            reported_duplicates: BTreeSet::new(),
            project_indexed: false,
            diagnostics: Vec::new(),
            is_incomplete: false,
            visiting: Vec::new(),
            visited: BTreeSet::new(),
            ordered: Vec::new(),
            reported_cycles: BTreeSet::new(),
        }
    }

    /// Package of a loaded file: the package whose root is the deepest one
    /// containing the file, otherwise the project's own package.
    fn package_for_file(&self, file: &Path) -> String {
        self.context
            .package_roots
            .iter()
            .find(|(root, _)| file.starts_with(root))
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| self.context.root_package.clone())
    }

    fn finish(mut self) -> PackageLoadResult {
        let module_order = self
            .ordered
            .iter()
            .filter_map(|path| self.module_path_by_file.get(path).cloned())
            .collect::<Vec<_>>();

        let parsed_module_count = self.parse_cache.len();
        let (mut program, item_modules, module_imports, module_files, module_packages) =
            self.merge_program();
        if let Some(program) = &mut program {
            let modules = type_names::Modules {
                of_items: &item_modules,
                imports: &module_imports,
                packages: &module_packages,
                files: &module_files,
                entry_file: "",
            };
            impl_heads::decide(program, &modules);
        }

        PackageLoadResult {
            program,
            diagnostics: self.diagnostics,
            module_order,
            parsed_module_count,
            item_modules,
            module_imports,
            module_files,
            module_packages,
        }
    }

    fn ensure_project_indexed(&mut self) {
        self.project_indexed = true;
        self.context.project.get_or_init(|| {
            request::index(
                std::slice::from_ref(&self.project_root),
                &self.context.excluded,
                self.sources,
            )
        });
    }

    /// Only a complete parse can confirm that a candidate declares this name.
    /// For example an unrecoverable error can leave it without a program.
    fn register_candidates(&mut self, key: &str) {
        let context = self.context;
        let local = context.project.get().filter(|_| self.project_indexed);
        let candidates = context
            .dependencies
            .get(key)
            .into_iter()
            .chain(local.and_then(|index| index.get(key)))
            .flatten();
        for file in candidates {
            if self.module_path_by_file.contains_key(file) || self.ensure_parsed(file).is_err() {
                continue;
            }
            if let Some(module) = self
                .parse_cache
                .get(file)
                .and_then(|parsed| parsed.program.as_ref())
                .and_then(|program| program.module.as_ref())
                .cloned()
            {
                self.register_module(&module.path, file, module.span);
            }
        }
    }

    fn register_module(&mut self, module_path: &[String], file: &Path, span: Span) {
        let key = module_path.join(".");
        self.module_path_by_file
            .entry(file.to_path_buf())
            .or_insert_with(|| module_path.to_vec());
        match self.module_index.get(&key) {
            None => {
                self.module_index.insert(key, file.to_path_buf());
            }
            Some(existing) if existing == file => {}
            Some(_) => {
                let duplicates = self.duplicate_modules.entry(key).or_default();
                if !duplicates.iter().any(|(path, _)| path == file) {
                    duplicates.push((file.to_path_buf(), span));
                }
            }
        }
    }

    /// Looks up an indexed module and reports E2105 once if the name is declared
    /// by more than one file.
    fn lookup_module(&mut self, key: &str) -> Option<PathBuf> {
        self.register_candidates(key);
        let path = self.module_index.get(key)?.clone();
        self.report_duplicates(key, &path);
        Some(path)
    }

    /// Reports E2105 once for the other files that declare the module `key` of `path`.
    fn report_duplicates(&mut self, key: &str, path: &Path) {
        let Some(duplicates) = self.duplicate_modules.get(key) else {
            return;
        };
        if !self.reported_duplicates.insert(key.to_string()) {
            return;
        }
        for (duplicate, span) in duplicates {
            // The visit of `path` has the error about this one.
            if with_other_ending(path).is_some_and(|other| other == *duplicate) {
                continue;
            }
            let error = Diagnostic::error(
                "E2105",
                format!("duplicate module declaration '{key}'"),
                &machine_paths::normalize_separators_path(duplicate),
                *span,
            );
            let mut help = format!("module '{key}' is already declared in {}", path.display());
            if path.extension() != duplicate.extension() {
                help += "; delete the file that is out of date, or give its module another name";
            }
            self.diagnostics.push(error.with_help(help));
        }
    }

    /// Reports E2105 when `file`, which the program uses, is there with the other ending too.
    /// One of the two is out of date, and nothing else says which one the program has.
    fn check_other_ending(&mut self, file: &Path) {
        let Some(other) = with_other_ending(file).filter(|other| self.has_file(other)) else {
            return;
        };
        // A link can give one file both names.
        if canonical_or_self(other.clone()) == file {
            return;
        }
        let is_new = file
            .extension()
            .is_some_and(|it| it == source_files::ENDINGS[0]);
        let (new, old) = if is_new {
            (file, &*other)
        } else {
            (&*other, file)
        };
        let new = machine_paths::normalize_separators_path(new);
        let old = machine_paths::normalize_separators_path(old);
        self.diagnostics.push(error_of_two(&new, &old));
    }

    /// Loads the program. A `for` loop or a range needs `std.iterator`, but most programs
    /// with one use no map, set or deque. So the first try leaves these parts out, until a
    /// file needs them. When that file comes after `std.iterator`, a second try loads the
    /// program with all of them.
    fn visit_entry(&mut self) -> anyhow::Result<()> {
        let earlier_diagnostics = self.diagnostics.len();
        self.visit_path(self.entry_path.clone(), true)?;
        if !self.needs_whole_iterator {
            return Ok(());
        }
        let Some((path, program)) = self.whole_iterator.take() else {
            return Ok(());
        };
        if let Some(parsed) = self.parse_cache.get_mut(&path) {
            *parsed = program;
        }
        self.diagnostics.truncate(earlier_diagnostics);
        self.reported_duplicates.clear();
        self.reported_cycles.clear();
        self.visited.clear();
        self.ordered.clear();
        self.visit_path(self.entry_path.clone(), true)
    }

    /// Takes the parts about the [`COLLECTIONS`] out of `path` when it is `std.iterator`.
    fn leave_collections_out(&mut self, path: &Path) {
        let Some(parsed) = self.parse_cache.get_mut(path) else {
            return;
        };
        let module = parsed
            .program
            .as_ref()
            .and_then(|program| program.module.as_ref());
        if !module.is_some_and(|module| module.path.join(".") == ITERATOR_MODULE) {
            return;
        }
        let whole = Rc::clone(parsed);
        let program = Rc::make_mut(parsed)
            .program
            .as_mut()
            .expect("iterator module");
        let is_collection = |module: &str| COLLECTIONS.iter().any(|(name, _)| *name == module);
        program
            .imports
            .retain(|import| !is_collection(&import.path.join(".")));
        program.items.retain(|item| !is_about_collections(item));
        self.whole_iterator = Some((path.to_path_buf(), whole));
    }

    /// Reports a `std` that belongs to another compiler, for example an older one, and a
    /// file of the project or of a dependency that would replace a module of `std`.
    /// Nothing else shows it: such a program can compile and do something else.
    fn check_std(&mut self) {
        let files = self.ordered.iter().map(PathBuf::as_path);
        let other = toolchain::other_std(files).or_else(|| {
            let (module, file) = self.own_file_of_std_module()?;
            let file = machine_paths::normalize_separators_path(&file);
            Some(toolchain::OtherStd {
                message: format!("only the standard library has `{module}`: '{file}' is not used"),
                help: "remove the file, or give its module another name; to work on the standard library itself, set `LIYANA_STD_ROOT` to its folder",
                is_error: false,
            })
        });
        let Some(other) = other else {
            return;
        };
        let entry = self.parse_cache.get(&self.entry_path);
        let program = entry.and_then(|entry| entry.program.as_ref());
        let mut imports = program.iter().flat_map(|program| &program.imports);
        let import = imports.find(|import| import.path.first().is_some_and(|it| it == "std"));
        let file = machine_paths::normalize_separators_path(&self.entry_path);
        let span = import.map_or_else(|| Span::new(0, 0), |import| import.span);
        let report = match other.is_error {
            true => Diagnostic::error,
            false => Diagnostic::warning,
        };
        let diagnostic = report("E2127", other.message, &file, span);
        self.diagnostics.push(diagnostic.with_help(other.help));
    }

    fn merge_program(&mut self) -> MergedProgram {
        let empty = || {
            (
                None,
                Vec::new(),
                BTreeMap::new(),
                BTreeMap::new(),
                BTreeMap::new(),
            )
        };
        let Some(entry) = self.parse_cache.get(&self.entry_path) else {
            return empty();
        };
        let Some(entry_program) = entry.program.as_ref() else {
            return empty();
        };

        let module = entry_program.module.clone();
        let span = entry_program.span;
        let mut merged_items = Vec::new();
        let mut item_modules = Vec::new();
        let mut merged_imports: BTreeMap<String, ast::ImportDecl> = BTreeMap::new();
        let mut module_imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut module_files: BTreeMap<String, String> = BTreeMap::new();
        let mut module_packages: BTreeMap<String, String> = BTreeMap::new();
        for path in &self.ordered {
            if let Some(parsed) = self.parse_cache.remove(path) {
                // Consume each owned tree. Only a tree still needed by another
                // entry must be copied before impl-head resolution mutates it.
                if let Some(program) = Rc::unwrap_or_clone(parsed).program {
                    let module_name = program
                        .module
                        .as_ref()
                        .map(|m| m.path.join("."))
                        .unwrap_or_else(|| ROOT_MODULE.to_string());
                    module_files
                        .entry(module_name.clone())
                        .or_insert_with(|| machine_paths::normalize_separators_path(path));
                    let is_std = program
                        .module
                        .as_ref()
                        .and_then(|module| module.path.first())
                        .is_some_and(|root| root == "std");
                    if !is_std {
                        module_packages
                            .entry(module_name.clone())
                            .or_insert_with(|| self.package_for_file(path));
                    }
                    let imports_for_module = module_imports.entry(module_name).or_default();
                    for import in &program.imports {
                        merged_imports
                            .entry(import.path.join("."))
                            .or_insert_with(|| import.clone());
                        imports_for_module.insert(import.path.join("."));
                    }
                    for item in program.items {
                        item_modules.push(program.module.as_ref().map(|m| m.path.clone()));
                        merged_items.push(item);
                    }
                }
            }
        }

        (
            Some(ast::Program {
                module,
                imports: merged_imports.into_values().collect(),
                items: merged_items,
                span,
            }),
            item_modules,
            module_imports,
            module_files,
            module_packages,
        )
    }

    fn visit_path(&mut self, path: PathBuf, is_entry: bool) -> anyhow::Result<()> {
        let canonical = canonical_or_self(path);

        if self.visited.contains(&canonical) {
            return Ok(());
        }

        if let Some(pos) = self.visiting.iter().position(|p| p == &canonical) {
            let cycle = self.visiting[pos..]
                .iter()
                .chain(std::iter::once(&canonical))
                .map(|p| module_label(self.module_path_by_file.get(p), p))
                .collect::<Vec<_>>();
            let (cycle_key, cycle_text) = canonicalize_cycle(&cycle);
            if self.reported_cycles.insert(cycle_key) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E2103",
                        format!("import cycle detected: {cycle_text}"),
                        &machine_paths::normalize_separators_path(&canonical),
                        Span::new(0, 0),
                    )
                    .with_help("break the cycle by extracting shared code into a separate module"),
                );
            }
            return Ok(());
        }

        self.check_other_ending(&canonical);
        self.ensure_parsed(&canonical)?;
        if !is_entry && !self.needs_whole_iterator {
            self.leave_collections_out(&canonical);
        }
        let Some(parsed) = self.parse_cache.get(&canonical) else {
            return Ok(());
        };
        self.diagnostics.extend(parsed.diagnostics.clone());

        let Some(program) = &parsed.program else {
            self.visited.insert(canonical);
            return Ok(());
        };
        self.needs_whole_iterator |= needs_collections(program, parsed.names_collections);
        let uses_iterator = program_uses_compiler_iterator_helpers(program);
        // The rest needs no copy of the items.
        let program = ast::Program {
            module: program.module.clone(),
            imports: program.imports.clone(),
            items: Vec::new(),
            span: program.span,
        };

        if let Some(module) = &program.module {
            self.register_candidates(&module.path.join("."));
            // Loaded files never count as duplicates: the entry may be a copy of
            // an indexed module (for example a test harness copy) and shadows it.
            self.module_path_by_file
                .entry(canonical.clone())
                .or_insert_with(|| module.path.clone());
            self.module_index
                .entry(module.path.join("."))
                .or_insert_with(|| canonical.clone());
        }

        if let Some(module) = program
            .module
            .as_ref()
            .filter(|module| module.path.first().is_some_and(|root| root == "std"))
        {
            if !Self::is_under_std_root(&canonical) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1314",
                        format!(
                            "module name '{}' is reserved for the standard library",
                            module.path.join(".")
                        ),
                        &machine_paths::normalize_separators_path(&canonical),
                        module.span,
                    )
                    .with_help(
                        "rename the module: only the standard library that this compiler uses has modules `std.*`, and never a folder of a project or a package. To work on that library, set `LIYANA_STD_ROOT` to its folder",
                    ),
                );
            }
        }

        if !is_entry && program.module.is_none() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E2101",
                    "non-entry module must declare `module ...;`",
                    &machine_paths::normalize_separators_path(&canonical),
                    program.span,
                )
                .with_help("add a module declaration matching the import path"),
            );
        }

        self.visiting.push(canonical.clone());

        let mut imports = program
            .imports
            .iter()
            .map(|i| (i.path.join("."), i.clone()))
            .collect::<Vec<_>>();
        let module_is_std = program
            .module
            .as_ref()
            .and_then(|module| module.path.first())
            .map(|root| root == "std")
            .unwrap_or(false);
        if !module_is_std && uses_iterator && !imports.iter().any(|(key, _)| key == ITERATOR_MODULE)
        {
            imports.push((
                ITERATOR_MODULE.to_string(),
                ast::ImportDecl {
                    path: vec!["std".to_string(), "iterator".to_string()],
                    span: program.span,
                },
            ));
        }
        imports.sort_by(|a, b| a.0.cmp(&b.0));

        for (_, import) in imports {
            if let Some(target) = self.resolve_import(&canonical, &import)? {
                self.visit_path(target, false)?;
            }
        }

        self.visiting.pop();
        self.visited.insert(canonical.clone());
        self.ordered.push(canonical);

        Ok(())
    }

    fn resolve_import(
        &mut self,
        current_file: &Path,
        import: &ast::ImportDecl,
    ) -> anyhow::Result<Option<PathBuf>> {
        let key = import.path.join(".");
        let is_std = import.path.first().map(String::as_str) == Some("std");

        // A module `std.*` of a project or a package takes the place of none of `std`.
        if !is_std {
            if let Some(path) = self.lookup_module(&key) {
                return Ok(Some(path));
            }
        }

        let mut message = format!("cannot resolve import '{key}'");
        let mut help = "create the module file and declaration, or fix the import path".to_string();
        if is_std {
            match self.std_file(&import.path) {
                Ok(Some(path)) => return Ok(Some(path)),
                Ok(None) => {
                    if let Some(successor) = help_for_removed_module(&key) {
                        message = format!("`{key}` is not a part of `std` any more");
                        help = successor;
                    }
                }
                Err(reason) => help = format!("{reason:#}"),
            }
        } else if let Some(path) = self.conventional_module_file(&import.path) {
            return Ok(Some(path));
        }

        self.ensure_project_indexed();
        if let Some(path) = self.lookup_module(&key) {
            return Ok(Some(path));
        }

        let mut files = self.conventional_candidates(&import.path).into_iter();
        if let Some(path) = files.find(|file| self.has_file(file)) {
            return Ok(Some(path));
        }
        if self.is_incomplete && !is_std {
            return Ok(None);
        }
        if import.path.iter().any(|part| lexer::is_wrong_name(part)) {
            return Ok(None);
        }

        self.diagnostics.push(
            Diagnostic::error(
                "E2100",
                message,
                &machine_paths::normalize_separators_path(current_file),
                import.span,
            )
            .with_help(help),
        );
        Ok(None)
    }

    fn has_file(&self, path: &Path) -> bool {
        is_there(path, self.sources)
    }

    /// The file of a module of `std`.
    fn std_file(&mut self, path: &[String]) -> anyhow::Result<Option<PathBuf>> {
        if path.len() < 2 {
            return Ok(None);
        }
        if let Some(file) = self.std_files.get(path) {
            return Ok(Some(file.clone()));
        }
        let module = path[1..].join("/");
        let file = toolchain::std_file(&module, |file| self.has_file(file))?;
        if let Some(file) = &file {
            self.std_files.insert(path.to_vec(), file.clone());
        }
        Ok(file)
    }

    /// A file of the project or of a dependency that declares a module which `std` has too.
    /// Nothing uses it.
    fn own_file_of_std_module(&mut self) -> Option<(String, PathBuf)> {
        for (path, used) in self.std_files.clone() {
            self.register_candidates(&path.join("."));
            let of_dependency = self.module_index.get(&path.join(".")).cloned();
            let of_project = self.conventional_candidates(&path);
            for file in of_project.into_iter().chain(of_dependency) {
                if !self.has_file(&file) {
                    continue;
                }
                let file = canonical_or_self(file);
                if file == used || self.ensure_parsed(&file).is_err() {
                    continue;
                }
                let parsed = self.parse_cache.get(&file);
                let program = parsed.and_then(|parsed| parsed.program.as_ref());
                let module = program.and_then(|program| program.module.as_ref());
                if module.is_some_and(|module| module.path == path) {
                    return Some((path.join("."), file));
                }
            }
        }
        None
    }

    /// The files that `import a.b;` means when they are there. The ones with the present
    /// ending come first in each folder.
    fn conventional_candidates(&self, path: &[String]) -> Vec<PathBuf> {
        let names = source_files::names_of(&path.join("/"));
        let folders = [self.project_root.clone(), self.project_root.join("src")];
        let files = folders
            .iter()
            .flat_map(|folder| names.iter().map(|name| folder.join(name)));
        files.collect()
    }

    /// Resolves `import a.b;` to `a/b.liy` or `src/a/b.liy` under the project
    /// root without scanning the project, when that file declares `module a.b;`.
    /// Another one of these files with the same module and the other ending is an error.
    fn conventional_module_file(&mut self, path: &[String]) -> Option<PathBuf> {
        let mut found: Option<PathBuf> = None;
        for candidate in self.conventional_candidates(path) {
            let has_ending_of = |found: &PathBuf| found.extension() == candidate.extension();
            if found.as_ref().is_some_and(has_ending_of) || !self.has_file(&candidate) {
                continue;
            }
            let canonical = canonical_or_self(candidate);
            if self.ensure_parsed(&canonical).is_err() {
                continue;
            }
            let declared = self
                .parse_cache
                .get(&canonical)
                .and_then(|parsed| parsed.program.as_ref())
                .and_then(|program| program.module.as_ref())
                .filter(|module| module.path.as_slice() == path)
                .map(|module| module.span);
            if let Some(span) = declared {
                self.register_module(path, &canonical, span);
                found.get_or_insert(canonical);
            }
        }
        if let Some(found) = &found {
            self.report_duplicates(&path.join("."), found);
        }
        found
    }

    fn is_under_std_root(file: &Path) -> bool {
        let roots = toolchain::std_import_roots();
        roots.iter().any(|root| file.starts_with(root))
    }

    fn ensure_parsed(&mut self, file: &Path) -> anyhow::Result<()> {
        let canonical = canonical_or_self(file.to_path_buf());
        if self.parse_cache.contains_key(&canonical) {
            return Ok(());
        }
        if let Some(parsed) = self
            .shared
            .as_ref()
            .and_then(|shared| shared.get(&canonical))
        {
            self.parse_cache.insert(canonical, Rc::clone(parsed));
            return Ok(());
        }
        let on_disk;
        let source = match self.sources.get(&canonical) {
            Some(open) => open,
            None => {
                on_disk = fs::read_to_string(&canonical)?;
                &on_disk
            }
        };
        let parse = || {
            let parse_label = machine_paths::normalize_separators_path(&canonical);
            let (program, diagnostics) = parser::parse(source, &parse_label);
            Rc::new(ParsedModule {
                program,
                diagnostics,
                names_collections: names_collections(source),
            })
        };
        let parsed = match &mut self.history {
            Some(cache) => cache.parse(&canonical, source, parse),
            None => parse(),
        };
        if let Some(shared) = &mut self.shared {
            shared.insert(canonical.clone(), Rc::clone(&parsed));
        }
        self.parse_cache.insert(canonical, parsed);
        Ok(())
    }
}

/// The file that a program starts with: `input` itself, or the main file of
/// the project in that folder.
pub(crate) fn resolve_entry_path(input: &Path, sources: &Sources) -> anyhow::Result<PathBuf> {
    if !input.is_dir() {
        return Ok(input.to_path_buf());
    }
    let exists = |file: &Path| is_there(file, sources);
    let manifest = read_manifest(input)?;
    Ok(input.join(match &manifest {
        Some(manifest) => manifest.main_file(input, exists),
        None => source_files::main_file(input, exists),
    }))
}

/// Recursively collects the sources under `root` for module indexing.
///
/// Hidden files and directories (`.git`, `.liyana-cache`, ...), `target` and `node_modules`
/// are skipped. Unreadable directories are skipped instead of failing the load,
/// and symlinked directories are visited at most once so link cycles terminate.
pub(crate) fn collect_sources(root: &Path, out: &mut Vec<PathBuf>) {
    let mut visited_dirs = BTreeSet::new();
    collect_sources_inner(root, out, &mut visited_dirs);
}

fn collect_sources_inner(
    root: &Path,
    out: &mut Vec<PathBuf>,
    visited_dirs: &mut BTreeSet<PathBuf>,
) {
    if !visited_dirs.insert(canonical_or_self(root.to_path_buf())) {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut entries = entries.filter_map(Result::ok).collect::<Vec<_>>();
    entries.sort_by_key(|e| e.path());

    for entry in entries {
        let path = entry.path();
        if is_hidden(&path) {
            continue;
        }

        if path.is_dir() {
            if matches!(entry.file_name().to_str(), Some("target" | "node_modules")) {
                continue;
            }
            collect_sources_inner(&path, out, visited_dirs);
            continue;
        }

        if is_source(&path) {
            out.push(path);
        }
    }
}

fn path_matches_any_root(path: &Path, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|root| path == root || path.starts_with(root))
}

/// Names the project's package and every dependency package root.
///
/// A package is named by `[package] name` in its `liyana.toml`, or by its root
/// directory when it has none (a project checked without `liyana.toml` is one
/// package). Names stay unique per root: a second root whose name is already
/// taken is named `name (path)`. The roots, the project root included, come
/// back deepest first, so a package nested inside another package's tree
/// (`deps/util` under the project) owns its own files.
fn package_names(
    project_root: &Path,
    module_roots: &[PathBuf],
    source_roots: &[PathBuf],
) -> (String, Vec<(PathBuf, String)>) {
    let project_root = canonical_or_self(project_root.to_path_buf());
    let mut used: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut name_for = |root: &Path| -> String {
        let name = read_manifest(root)
            .ok()
            .flatten()
            .map(|manifest| manifest.package_name)
            .or_else(|| {
                root.file_name()
                    .map(|name| name.to_string_lossy().to_string())
            })
            .unwrap_or_else(|| machine_paths::normalize_separators_path(root));
        match used.get(&name) {
            None => {
                used.insert(name.clone(), root.to_path_buf());
                name
            }
            Some(owner) if owner == root => name,
            Some(_) => {
                let unique = format!(
                    "{name} ({})",
                    machine_paths::normalize_separators_path(root)
                );
                used.insert(unique.clone(), root.to_path_buf());
                unique
            }
        }
    };
    let root_package = name_for(&project_root);
    let mut roots = module_roots
        .iter()
        .chain(source_roots)
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|root| root != &project_root)
        .collect::<Vec<_>>();
    roots.push(project_root.clone());
    roots.sort_by(|a, b| {
        b.components()
            .count()
            .cmp(&a.components().count())
            .then_with(|| a.cmp(b))
    });
    let package_roots = roots
        .into_iter()
        .map(|root| {
            let name = name_for(&root);
            (root, name)
        })
        .collect();
    (root_package, package_roots)
}

fn canonical_or_self(path: PathBuf) -> PathBuf {
    fs::canonicalize(&path).unwrap_or(path)
}

fn module_label(module: Option<&Vec<String>>, path: &Path) -> String {
    module
        .map(|m| m.join("."))
        .unwrap_or_else(|| machine_paths::normalize_separators_path(path))
}

fn canonicalize_cycle(cycle: &[String]) -> (String, String) {
    let mut nodes = cycle.to_vec();
    if nodes.len() > 1 && nodes.first() == nodes.last() {
        nodes.pop();
    }
    if nodes.is_empty() {
        return (String::new(), String::new());
    }
    if nodes.len() == 1 {
        let node = nodes[0].clone();
        return (node.clone(), format!("{node} -> {node}"));
    }

    let mut best: Option<Vec<String>> = None;
    for candidate_seq in [nodes.clone(), {
        let mut rev = nodes.clone();
        rev.reverse();
        rev
    }] {
        for start in 0..candidate_seq.len() {
            let mut rotated = candidate_seq[start..].to_vec();
            rotated.extend_from_slice(&candidate_seq[..start]);
            let replace = best
                .as_ref()
                .map(|current| rotated.join("|") < current.join("|"))
                .unwrap_or(true);
            if replace {
                best = Some(rotated);
            }
        }
    }

    let mut best = best.unwrap_or(nodes);
    let key = best.join("|");
    best.push(best[0].clone());
    let display = best.join(" -> ");
    (key, display)
}

/// The file is the module of a map, set or deque, or it is outside of `std` and can see
/// that parts of `std.iterator` are missing: it has a name of the [`COLLECTIONS`], or it
/// imports one of the modules.
fn needs_collections(program: &ast::Program, has_name: bool) -> bool {
    let is_collection = |module: &str| COLLECTIONS.iter().any(|(name, _)| *name == module);
    let module = program.module.as_ref().map(|it| it.path.join("."));
    match module.filter(|module| module.starts_with("std.")) {
        Some(module) => is_collection(&module),
        None => {
            let mut imports = program.imports.iter().map(|import| import.path.join("."));
            has_name || imports.any(|it| it == ITERATOR_MODULE || is_collection(&it))
        }
    }
}

/// `source` has the name of a type of the [`COLLECTIONS`], or its module before a `.`.
/// A comment counts too: it only makes the program load what it does not need.
fn names_collections(source: &str) -> bool {
    let is_word = |it: char| it.is_alphanumeric() || it == '_';
    COLLECTIONS.iter().any(|(module, name)| {
        let module = module.trim_start_matches("std.");
        source.match_indices(name).any(|(at, _)| {
            !source[..at].ends_with(is_word) && !source[at + name.len()..].starts_with(is_word)
        }) || source.match_indices(module).any(|(at, _)| {
            let rest = source[at + module.len()..].trim_start();
            !source[..at].ends_with(is_word) && rest.starts_with('.')
        })
    })
}

/// A function of `std.iterator` that takes a map, set or deque, or an `impl` for one.
fn is_about_collections(item: &ast::Item) -> bool {
    let is_collection = |ty: &ast::TypeExpr| match &ty.kind {
        ast::TypeKind::Named { name, .. } => COLLECTIONS.iter().any(|(_, it)| it == name),
        _ => false,
    };
    match item {
        ast::Item::Function(function) => function.params.iter().any(|it| is_collection(&it.ty)),
        ast::Item::Impl(implementation) => implementation.trait_args.iter().any(is_collection),
        _ => false,
    }
}

fn program_uses_compiler_iterator_helpers(program: &ast::Program) -> bool {
    program
        .items
        .iter()
        .any(item_uses_compiler_iterator_helpers)
}

fn item_uses_compiler_iterator_helpers(item: &ast::Item) -> bool {
    match item {
        ast::Item::Function(func) => function_uses_compiler_iterator_helpers(func),
        ast::Item::Impl(impl_def) => impl_def
            .methods
            .iter()
            .any(function_uses_compiler_iterator_helpers),
        ast::Item::Trait(trait_def) => trait_def
            .methods
            .iter()
            .any(function_uses_compiler_iterator_helpers),
        ast::Item::Struct(def) => {
            def.fields.iter().any(|field| {
                field
                    .default_value
                    .as_ref()
                    .map(expr_uses_compiler_iterator_helpers)
                    .unwrap_or(false)
            }) || def
                .invariant
                .as_ref()
                .map(expr_uses_compiler_iterator_helpers)
                .unwrap_or(false)
        }
        ast::Item::Enum(_) | ast::Item::Effect(_) => false,
    }
}

fn function_uses_compiler_iterator_helpers(func: &ast::Function) -> bool {
    func.requires
        .as_ref()
        .map(expr_uses_compiler_iterator_helpers)
        .unwrap_or(false)
        || func
            .ensures
            .as_ref()
            .map(expr_uses_compiler_iterator_helpers)
            .unwrap_or(false)
        || block_uses_compiler_iterator_helpers(&func.body)
}

fn block_uses_compiler_iterator_helpers(block: &ast::Block) -> bool {
    block.stmts.iter().any(stmt_uses_compiler_iterator_helpers)
        || block
            .tail
            .as_ref()
            .map(|expr| expr_uses_compiler_iterator_helpers(expr))
            .unwrap_or(false)
}

fn stmt_uses_compiler_iterator_helpers(stmt: &ast::Stmt) -> bool {
    match stmt {
        ast::Stmt::Let { expr, .. } | ast::Stmt::Assert { expr, .. } => {
            expr_uses_compiler_iterator_helpers(expr)
        }
        ast::Stmt::Assign { path, expr, .. } => {
            ast::place_index_exprs(path).any(expr_uses_compiler_iterator_helpers)
                || expr_uses_compiler_iterator_helpers(expr)
        }
        ast::Stmt::Expr { expr, .. } => expr_uses_compiler_iterator_helpers(expr),
        ast::Stmt::Return { expr, .. } => expr
            .as_ref()
            .map(expr_uses_compiler_iterator_helpers)
            .unwrap_or(false),
    }
}

fn expr_uses_compiler_iterator_helpers(expr: &ast::Expr) -> bool {
    match &expr.kind {
        ast::ExprKind::Call { callee, args, .. } => {
            matches!(
                &callee.kind,
                ast::ExprKind::Var(name)
                    if name == "aic_for_into_iter" || name == "aic_for_next_iter"
            ) || expr_uses_compiler_iterator_helpers(callee)
                || args.iter().any(expr_uses_compiler_iterator_helpers)
        }
        ast::ExprKind::TemplateLiteral { args, .. } => {
            args.iter().any(expr_uses_compiler_iterator_helpers)
        }
        ast::ExprKind::Closure { body, .. } => block_uses_compiler_iterator_helpers(body),
        ast::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            expr_uses_compiler_iterator_helpers(cond)
                || block_uses_compiler_iterator_helpers(then_block)
                || block_uses_compiler_iterator_helpers(else_block)
        }
        ast::ExprKind::While { cond, body, .. } => {
            expr_uses_compiler_iterator_helpers(cond) || block_uses_compiler_iterator_helpers(body)
        }
        ast::ExprKind::Loop { body, .. } => block_uses_compiler_iterator_helpers(body),
        ast::ExprKind::Break { expr, .. } | ast::ExprKind::Return { expr } => expr
            .as_ref()
            .map(|value| expr_uses_compiler_iterator_helpers(value))
            .unwrap_or(false),
        ast::ExprKind::Match { expr, arms } => {
            expr_uses_compiler_iterator_helpers(expr)
                || arms.iter().any(|arm| {
                    arm.guard
                        .as_ref()
                        .map(expr_uses_compiler_iterator_helpers)
                        .unwrap_or(false)
                        || expr_uses_compiler_iterator_helpers(&arm.body)
                })
        }
        ast::ExprKind::Binary { lhs, rhs, .. } => {
            expr_uses_compiler_iterator_helpers(lhs) || expr_uses_compiler_iterator_helpers(rhs)
        }
        ast::ExprKind::Unary { expr, .. }
        | ast::ExprKind::Borrow { expr, .. }
        | ast::ExprKind::Await { expr }
        | ast::ExprKind::Try { expr } => expr_uses_compiler_iterator_helpers(expr),
        ast::ExprKind::UnsafeBlock { block } | ast::ExprKind::Block { block } => {
            block_uses_compiler_iterator_helpers(block)
        }
        ast::ExprKind::StructInit { fields, .. } => fields
            .iter()
            .any(|(_, value, _)| expr_uses_compiler_iterator_helpers(value)),
        ast::ExprKind::FieldAccess { base, .. } => expr_uses_compiler_iterator_helpers(base),
        ast::ExprKind::Int(..)
        | ast::ExprKind::Float(..)
        | ast::ExprKind::Bool(_)
        | ast::ExprKind::Char(_)
        | ast::ExprKind::String(_)
        | ast::ExprKind::Unit
        | ast::ExprKind::Var(_)
        | ast::ExprKind::Continue { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use crate::package_workflow::generate_and_write_lockfile;

    use super::{canonical_or_self, load_entry_with_sources};
    use super::{load_entry, load_entry_with_options, LoadOptions, COLLECTIONS, ITERATOR_MODULE};

    #[test]
    fn loads_multi_file_package_deterministically() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();

        fs::create_dir_all(root.join("src")).expect("mkdir src");
        fs::write(
            root.join("liyana.toml"),
            "[package]\nname = \"demo\"\nmain = \"src/main.liy\"\n",
        )
        .expect("write manifest");

        fs::write(
            root.join("src/main.liy"),
            "module app.main;\nimport app.math;\nfn main() -> Int { add(1, 2) }\n",
        )
        .expect("write main");

        fs::write(
            root.join("src/math.liy"),
            "module app.math;\nfn add(x: Int, y: Int) -> Int { x + y }\n",
        )
        .expect("write math");

        let loaded = load_entry(&root.join("src/main.liy")).expect("load package");
        assert!(
            loaded.diagnostics.is_empty(),
            "diags={:#?}",
            loaded.diagnostics
        );
        let program = loaded.program.expect("program");
        assert!(program.items.len() >= 2);
        assert_eq!(
            loaded.module_order,
            vec![
                vec!["app".to_string(), "math".to_string()],
                vec!["app".to_string(), "main".to_string()]
            ]
        );
        assert!(loaded.parsed_module_count >= 2);
    }

    #[test]
    fn std_module_names_are_reserved_outside_std_roots() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        fs::create_dir_all(root.join("src")).expect("mkdir src");
        fs::write(
            root.join("liyana.toml"),
            "[package]\nname = \"demo\"\nmain = \"src/main.liy\"\n",
        )
        .expect("write manifest");
        fs::write(
            root.join("src/main.liy"),
            "module app.main;\nimport std.hack;\nfn main() -> Int { 0 }\n",
        )
        .expect("write main");
        // Found by the conventional path lookup, but not under a std root.
        fs::create_dir_all(root.join("src/std")).expect("mkdir src/std");
        fs::write(
            root.join("src/std/hack.liy"),
            "module std.hack;\nfn f() -> Int { 1 }\n",
        )
        .expect("write hack");
        let loaded = load_entry(&root.join("src/main.liy")).expect("load package");
        let e1314 = loaded
            .diagnostics
            .iter()
            .filter(|d| d.code == "E1314")
            .collect::<Vec<_>>();
        assert_eq!(e1314.len(), 1, "{:#?}", loaded.diagnostics);
        assert!(e1314[0]
            .message
            .contains("module name 'std.hack' is reserved for the standard library"));

        // The entry file itself.
        fs::write(
            root.join("src/main.liy"),
            "module std.main;\nfn main() -> Int { 0 }\n",
        )
        .expect("write main");
        let loaded = load_entry(&root.join("src/main.liy")).expect("load package");
        assert!(
            loaded.diagnostics.iter().any(|d| d.code == "E1314"),
            "{:#?}",
            loaded.diagnostics
        );
    }

    /// A module `std.*` has rights that no other one has, so a folder of a project or of a
    /// dependency adds none to `std` and replaces none.
    #[test]
    fn a_std_folder_of_a_project_or_a_dependency_is_no_std() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        let write = |file: &str, text: &str| {
            let file = root.join(file);
            fs::create_dir_all(file.parent().expect("folder")).expect("make folder");
            fs::write(file, text).expect("write file");
        };
        let errors = || {
            let loaded = load_entry(&root.join("app/src/main.liy")).expect("load package");
            let found = loaded.diagnostics.iter();
            let found = found.map(|it| (it.code.clone(), it.message.clone(), it.is_error()));
            (found.collect::<Vec<_>>(), loaded.module_files)
        };
        let reserved = |module: &str| {
            let message = format!("module name '{module}' is reserved for the standard library");
            ("E1314".to_string(), message, true)
        };
        let manifest = "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n";
        write("app/liyana.toml", manifest);
        let peek = "module std.peek;\npub fn at() -> Int { 1 }\n";
        let main = "module app.main;\nimport std.peek;\nfn main() -> Int { peek.at() }\n";
        write("app/src/main.liy", main);

        for file in ["app/std/peek.liy", "app/src/std/peek.liy", "app/src/x.liy"] {
            write(file, peek);
            assert_eq!(errors().0, [reserved("std.peek")], "{file}");
            fs::remove_file(root.join(file)).expect("remove file");
        }

        let with_dependency =
            format!("{manifest}\n[dependencies]\nlib = {{ path = \"../lib\" }}\n");
        write("app/liyana.toml", &with_dependency);
        let library = "[package]\nname = \"lib\"\nmain = \"src/main.liy\"\n";
        write("lib/liyana.toml", library);
        write("lib/src/main.liy", "module lib.main;\n");
        for file in ["lib/std/peek.liy", "lib/src/std/peek.liy"] {
            write(file, peek);
            assert_eq!(errors().0, [reserved("std.peek")], "{file}");
            fs::remove_file(root.join(file)).expect("remove file");
        }

        // A file with the name of a module that `std` has takes the place of none.
        let main = "module app.main;\nimport std.math;\nfn main() -> Int { math.abs(1) }\n";
        write("app/src/main.liy", main);
        write("lib/std/math.liy", "module std.math;\n");
        write("app/std/math.liy", "module std.math;\n");
        for file in ["app/std/math.liy", "lib/std/math.liy"] {
            let (found, files) = errors();
            assert!(!files["std.math"].ends_with(file), "{files:#?}");
            let [(code, message, is_error)] = &found[..] else {
                panic!("{found:#?}");
            };
            assert_eq!((code.as_str(), *is_error), ("E2127", false));
            assert!(message.starts_with("only the standard library has `std.math`"));
            assert!(message.contains(file), "{message}");
            fs::remove_file(root.join(file)).expect("remove file");
        }
        assert_eq!(errors().0, []);
    }

    #[test]
    fn maps_each_loaded_module_to_its_package() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        fs::create_dir_all(root.join("src")).expect("mkdir src");
        fs::create_dir_all(root.join("deps/util/src")).expect("mkdir dep");
        fs::write(
            root.join("liyana.toml"),
            "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n\n[dependencies]\nutil = { path = \"deps/util\" }\n",
        )
        .expect("write manifest");
        fs::write(
            root.join("deps/util/liyana.toml"),
            "[package]\nname = \"util\"\nmain = \"src/math.liy\"\n",
        )
        .expect("write dep manifest");
        fs::write(
            root.join("deps/util/src/math.liy"),
            "module util.math;\npub fn add(x: Int, y: Int) -> Int { x + y }\n",
        )
        .expect("write dep");
        fs::write(
            root.join("src/helper.liy"),
            "module app.helper;\npub(crate) fn two() -> Int { 2 }\n",
        )
        .expect("write helper");
        fs::write(
            root.join("src/main.liy"),
            "module app.main;\nimport app.helper;\nimport util.math;\nimport std.io;\nfn main() -> Int { math.add(helper.two(), 1) }\n",
        )
        .expect("write main");

        let loaded = load_entry(&root.join("src/main.liy")).expect("load package");
        assert!(
            loaded.diagnostics.is_empty(),
            "diags={:#?}",
            loaded.diagnostics
        );
        // The dependency lives inside the project tree; its own root wins.
        assert_eq!(
            loaded.module_packages.get("util.math").map(String::as_str),
            Some("util")
        );
        assert_eq!(
            loaded.module_packages.get("app.main").map(String::as_str),
            Some("app")
        );
        assert_eq!(
            loaded.module_packages.get("app.helper").map(String::as_str),
            Some("app")
        );
        // Std is exempt from package boundaries and never listed.
        assert!(loaded.module_files.contains_key("std.io"));
        assert!(!loaded.module_packages.contains_key("std.io"));
    }

    #[test]
    fn project_without_manifest_is_one_package() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path().join("loose");
        fs::create_dir_all(root.join("lib")).expect("mkdir lib");
        fs::write(
            root.join("main.liy"),
            "module app.main;\nimport app.lib.util;\nfn main() -> Int { util.f() }\n",
        )
        .expect("write main");
        fs::write(
            root.join("lib/util.liy"),
            "module app.lib.util;\npub(crate) fn f() -> Int { 1 }\n",
        )
        .expect("write util");

        let loaded = load_entry(&root.join("main.liy")).expect("load");
        assert!(
            loaded.diagnostics.is_empty(),
            "diags={:#?}",
            loaded.diagnostics
        );
        // Without `liyana.toml` the package is named after the entry directory.
        assert_eq!(
            loaded.module_packages.get("app.main").map(String::as_str),
            Some("loose")
        );
        assert_eq!(
            loaded
                .module_packages
                .get("app.lib.util")
                .map(String::as_str),
            Some("loose")
        );
    }

    #[test]
    fn reports_missing_module_with_actionable_help() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();

        fs::create_dir_all(root.join("src")).expect("mkdir src");
        fs::write(
            root.join("src/main.liy"),
            "module app.main;\nimport app.missing;\nfn main() -> Int { 0 }\n",
        )
        .expect("write main");

        let loaded = load_entry(&root.join("src/main.liy")).expect("load package");
        assert!(loaded.diagnostics.iter().any(|d| d.code == "E2100"));
        assert!(loaded
            .diagnostics
            .iter()
            .any(|d| d.help.iter().any(|h| h.contains("create the module file"))));
    }

    #[test]
    fn reports_single_canonical_cycle_diagnostic() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();

        fs::create_dir_all(root.join("src")).expect("mkdir src");
        fs::write(
            root.join("src/main.liy"),
            r#"module app.main;
import app.a;
import app.b;

fn main() -> Int { 0 }
"#,
        )
        .expect("write main");

        fs::write(
            root.join("src/a.liy"),
            r#"module app.a;
import app.b;

fn a() -> Int { 1 }
"#,
        )
        .expect("write a");

        fs::write(
            root.join("src/b.liy"),
            r#"module app.b;
import app.a;

fn b() -> Int { 2 }
"#,
        )
        .expect("write b");

        let loaded = load_entry(&root.join("src/main.liy")).expect("load package");
        let cycle_diags = loaded
            .diagnostics
            .iter()
            .filter(|d| d.code == "E2103")
            .collect::<Vec<_>>();
        assert_eq!(cycle_diags.len(), 1, "diags={:#?}", loaded.diagnostics);
        assert!(cycle_diags[0].message.contains("app.a -> app.b -> app.a"));
    }

    #[test]
    fn offline_load_uses_cache_without_duplicate_modules() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();

        fs::create_dir_all(root.join("src")).expect("mkdir src");
        fs::create_dir_all(root.join("deps/util/src")).expect("mkdir dep src");

        fs::write(
            root.join("liyana.toml"),
            r#"[package]
name = "app"
main = "src/main.liy"

[dependencies]
util = { path = "deps/util" }
"#,
        )
        .expect("write app manifest");

        fs::write(
            root.join("src/main.liy"),
            "module app.main;\nimport util.math;\nfn main() -> Int { util_answer() }\n",
        )
        .expect("write app main");

        fs::write(
            root.join("deps/util/liyana.toml"),
            r#"[package]
name = "util"
main = "src/math.liy"
"#,
        )
        .expect("write dep manifest");

        fs::write(
            root.join("deps/util/src/math.liy"),
            "module util.math;\nfn util_answer() -> Int { 42 }\n",
        )
        .expect("write dep source");

        generate_and_write_lockfile(root).expect("write lockfile");

        let loaded = load_entry_with_options(root, LoadOptions { offline: true }).expect("load");
        assert!(
            loaded.diagnostics.is_empty(),
            "unexpected diagnostics: {:#?}",
            loaded.diagnostics
        );
    }

    fn codes(loaded: &super::PackageLoadResult) -> Vec<String> {
        loaded.diagnostics.iter().map(|d| d.code.clone()).collect()
    }

    /// Siblings that would fail the load if they were parsed and indexed.
    fn write_hostile_siblings(root: &std::path::Path, count: usize) {
        fs::create_dir_all(root.join("scratch/nested")).expect("mkdir scratch");
        fs::write(root.join("broken.liy"), "trait T { fn f( ").expect("write broken");
        fs::write(
            root.join("dup_a.liy"),
            "module app.dup;\nfn a() -> Int { 1 }\n",
        )
        .expect("write dup a");
        fs::write(
            root.join("dup_b.liy"),
            "module app.dup;\nfn b() -> Int { 2 }\n",
        )
        .expect("write dup b");
        fs::write(root.join("not_utf8.liy"), [0xff_u8, 0xfe, 0x00, 0x41]).expect("write bytes");
        for idx in 0..count {
            fs::write(
                root.join(format!("scratch/nested/p{idx}.liy")),
                format!("module scratch.p{idx};\nfn f{idx}() -> Int {{ {idx} }}\n"),
            )
            .expect("write sibling");
        }
    }

    #[test]
    fn standalone_file_does_not_parse_unrelated_siblings() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        write_hostile_siblings(root, 200);
        fs::write(root.join("one.liy"), "fn main() -> Int { 0 }\n").expect("write entry");

        let loaded = load_entry(&root.join("one.liy")).expect("load");
        assert!(
            loaded.diagnostics.is_empty(),
            "diags={:#?}",
            loaded.diagnostics
        );
        assert_eq!(loaded.parsed_module_count, 1);
    }

    #[test]
    fn standalone_file_with_std_import_does_not_index_project() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        write_hostile_siblings(root, 50);
        fs::write(
            root.join("io.liy"),
            "import std.io;\nfn main() -> Int effects { io } capabilities { io } { print_int(1); 0 }\n",
        )
        .expect("write entry");

        let loaded = load_entry(&root.join("io.liy")).expect("load");
        assert!(
            loaded.diagnostics.is_empty(),
            "diags={:#?}",
            loaded.diagnostics
        );
        let sibling_parsed = loaded
            .module_files
            .values()
            .any(|file| file.contains("/scratch/") || file.contains("dup_"));
        assert!(!sibling_parsed, "files={:#?}", loaded.module_files);
        assert!(
            loaded.parsed_module_count < 50,
            "parsed {} modules",
            loaded.parsed_module_count
        );
    }

    #[test]
    fn a_loop_loads_maps_sets_and_deques_only_for_a_program_that_can_use_them() {
        let load = |source: &str, other: &str| {
            let dir = tempdir().expect("tempdir");
            let main = dir.path().join("main.liy");
            fs::write(&main, source).expect("write main");
            fs::write(dir.path().join("other.liy"), other).expect("write other");
            let loaded = load_entry(&main).expect("load");
            assert!(loaded.diagnostics.is_empty(), "{:#?}", loaded.diagnostics);
            let program = loaded.program.expect("program");
            let of_iterator = |module: &Option<Vec<String>>| {
                module
                    .as_ref()
                    .is_some_and(|it| it.join(".") == ITERATOR_MODULE)
            };
            let items = program.items.iter().zip(&loaded.item_modules);
            let items = items.filter(|(_, module)| of_iterator(module)).count();
            let modules = loaded.module_order.iter().map(|it| it.join("."));
            let modules = modules.collect::<Vec<_>>();
            let collections = COLLECTIONS
                .iter()
                .filter(|(it, _)| modules.contains(&it.to_string()));
            let collections = collections.count();
            // The order of the modules does not depend on the first try.
            let place = |name: &str| modules.iter().position(|it| it == name);
            if collections == 3 {
                assert!(place("std.map") < place(ITERATOR_MODULE), "{modules:?}");
            }
            let imports = loaded.module_imports.get(ITERATOR_MODULE);
            let imports = imports.map_or(0, |it| it.len());
            (items, collections, imports)
        };
        let of_loop = |rest: &str| format!("{rest}fn main() -> Int {{ for x in [1] {{ }}; 0 }}\n");
        let (whole, ..) = load("import std.iterator;\nfn main() -> Int { 0 }\n", "");
        let without = (whole - 9, 0, 2);
        let with = (whole, 3, 5);
        let cases = [
            ("import std.vec;\n", "", without),
            ("import std.range;\n", "", without),
            ("import std.string;\n", "", without),
            (
                "// a Mapping, a Settled `x.map(f)` and set_all.\n",
                "",
                without,
            ),
            ("import std.map;\n", "", with),
            ("import std.json;\n", "", without),
            // It comes after `std.iterator`, so the loader needs a second try.
            ("import std.set;\n", "", with),
            ("import std.iterator;\n", "", with),
            ("fn f(x: Set[Int]) -> Int { 0 }\n", "", with),
            ("fn f() -> Int { deque . new_deque(); 0 }\n", "", with),
            // Another file of the program can be the one that needs them.
            (
                "import other;\n",
                "module other;\nfn f() -> Int { 0 }\n",
                without,
            ),
            (
                "import other;\n",
                "module other;\nimport std.set;\nfn f() -> Int { 0 }\n",
                with,
            ),
            (
                "import other;\n",
                "module other;\nfn f(x: Map[Int, Int]) -> Int { 0 }\n",
                with,
            ),
        ];
        for (rest, other, expected) in cases {
            assert_eq!(load(&of_loop(rest), other), expected, "{rest} {other}");
        }
        assert_eq!(load("fn main() -> Int { 0 }\n", ""), (0, 0, 0));
    }

    #[test]
    fn conventional_module_path_resolves_without_project_scan() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        write_hostile_siblings(root, 50);
        fs::create_dir_all(root.join("app")).expect("mkdir app");
        fs::write(
            root.join("app/util.liy"),
            "module app.util;\nfn answer() -> Int { 42 }\n",
        )
        .expect("write util");
        fs::write(
            root.join("main.liy"),
            "module app.main;\nimport app.util;\nfn main() -> Int { answer() }\n",
        )
        .expect("write main");

        let loaded = load_entry(&root.join("main.liy")).expect("load");
        assert!(
            loaded.diagnostics.is_empty(),
            "diags={:#?}",
            loaded.diagnostics
        );
        assert_eq!(loaded.parsed_module_count, 2);
        assert_eq!(
            loaded.module_order,
            vec![
                vec!["app".to_string(), "util".to_string()],
                vec!["app".to_string(), "main".to_string()]
            ]
        );
    }

    #[test]
    fn non_conventional_layout_resolves_through_project_index() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        write_hostile_siblings(root, 10);
        fs::create_dir_all(root.join("lib/helpers")).expect("mkdir lib");
        fs::write(
            root.join("lib/helpers/numbers.liy"),
            "module app.util;\nfn answer() -> Int { 42 }\n",
        )
        .expect("write util");
        fs::write(
            root.join("main.liy"),
            "module app.main;\nimport app.util;\nfn main() -> Int { answer() }\n",
        )
        .expect("write main");

        let loaded = load_entry(&root.join("main.liy")).expect("load");
        // The scan parses siblings, but their errors (syntax, duplicate
        // `app.dup`, invalid UTF-8) belong to modules nobody imports.
        assert!(
            loaded.diagnostics.is_empty(),
            "diags={:#?}",
            loaded.diagnostics
        );
        assert_eq!(
            loaded.module_order,
            vec![
                vec!["app".to_string(), "util".to_string()],
                vec!["app".to_string(), "main".to_string()]
            ]
        );
    }

    #[test]
    fn duplicate_module_is_reported_once_when_imported() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        write_hostile_siblings(root, 0);
        fs::write(
            root.join("main.liy"),
            "module app.main;\nimport app.dup;\nfn main() -> Int { a() }\n",
        )
        .expect("write main");
        fs::write(
            root.join("other.liy"),
            "module app.other;\nimport app.dup;\nfn other() -> Int { 0 }\n",
        )
        .expect("write other");

        let loaded = load_entry(&root.join("main.liy")).expect("load");
        assert_eq!(
            codes(&loaded),
            vec!["E2105"],
            "diags={:#?}",
            loaded.diagnostics
        );
        let diag = &loaded.diagnostics[0];
        assert!(diag.message.contains("app.dup"), "diag={diag:#?}");
        assert!(
            diag.spans[0].file.ends_with("dup_b.liy"),
            "duplicate should point at the later declaration: {diag:#?}"
        );
    }

    #[test]
    fn a_file_that_is_not_saved_counts_with_both_endings() {
        let dir = tempdir().expect("tempdir");
        let root = canonical_or_self(dir.path().to_path_buf());
        fs::create_dir_all(root.join("src/app")).expect("make the folders");
        let main = "module app.main;\nimport app.util;\nfn main() -> Int { util.one() }\n";
        let util = "module app.util;\npub fn one() -> Int { 1 }\n";
        fs::write(root.join("src/app/util.aic"), util).expect("write a module");
        let load = |open: &[(&str, &str)]| {
            let open = open.iter();
            let open = open.map(|(name, text)| (root.join(name), text.to_string()));
            load_entry_with_sources(&root, LoadOptions::default(), &open.collect()).expect("load")
        };

        let loaded = load(&[("src/main.liy", main)]);
        assert_eq!(codes(&loaded), [""; 0], "{:#?}", loaded.diagnostics);
        assert!(loaded.module_files["app.util"].ends_with("src/app/util.aic"));

        let loaded = load(&[("src/main.liy", main), ("src/app/util.liy", util)]);
        assert_eq!(codes(&loaded), ["E2105"], "{:#?}", loaded.diagnostics);
        let error = &loaded.diagnostics[0];
        assert!(error.message.contains("src/app/util.liy`"), "{error:#?}");
        assert!(error.message.contains("src/app/util.aic`"), "{error:#?}");
    }

    #[test]
    fn entry_module_shadows_other_declarations_of_its_name() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        // `liyana test` checks a copy of a test file that declares the same module
        // as the original; the entry must not be reported as a duplicate.
        fs::create_dir_all(root.join(".aic-cache/harness")).expect("mkdir cache");
        fs::write(
            root.join("liyana.toml"),
            "[package]\nname = \"demo\"\nmain = \"copy.liy\"\n",
        )
        .expect("write manifest");
        fs::write(
            root.join("copy.liy"),
            "module app.main;\nfn copy() -> Int { 0 }\n",
        )
        .expect("write original");
        fs::write(
            root.join("util.liy"),
            "module helpers.util;\nfn one() -> Int { 1 }\n",
        )
        .expect("write util");
        let entry = root.join(".aic-cache/harness/main.liy");
        fs::write(
            &entry,
            "module app.main;\nimport helpers.util;\nfn main() -> Int { one() }\n",
        )
        .expect("write entry");

        let loaded = load_entry(&entry).expect("load");
        assert!(
            loaded.diagnostics.is_empty(),
            "diags={:#?}",
            loaded.diagnostics
        );
        assert_eq!(
            loaded.module_order,
            vec![
                vec!["helpers".to_string(), "util".to_string()],
                vec!["app".to_string(), "main".to_string()]
            ]
        );
    }

    #[test]
    fn an_import_with_two_underscores_at_the_start_of_a_name_has_one_error() {
        for import in ["__m", "app.__m", "std.__m"] {
            let dir = tempdir().expect("tempdir");
            let main = dir.path().join("main.liy");
            let source = format!("import {import};\nfn main() -> Int {{ 0 }}\n");
            fs::write(&main, source).expect("write main");
            let loaded = load_entry(&main).expect("load");
            assert_eq!(codes(&loaded), vec!["E0011"], "{import}");
        }
    }

    #[test]
    fn unresolved_import_still_reports_e2100_after_project_scan() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        write_hostile_siblings(root, 5);
        fs::write(
            root.join("main.liy"),
            "module app.main;\nimport app.nowhere;\nfn main() -> Int { 0 }\n",
        )
        .expect("write main");

        let loaded = load_entry(&root.join("main.liy")).expect("load");
        assert_eq!(
            codes(&loaded),
            vec!["E2100"],
            "diags={:#?}",
            loaded.diagnostics
        );
    }

    #[cfg(unix)]
    #[test]
    fn project_scan_skips_unreadable_directories_and_symlink_cycles() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        fs::create_dir_all(root.join("locked")).expect("mkdir locked");
        fs::write(root.join("locked/x.liy"), "module locked.x;\n").expect("write locked");
        fs::create_dir_all(root.join("lib")).expect("mkdir lib");
        std::os::unix::fs::symlink(root, root.join("lib/loop")).expect("symlink loop");
        fs::write(
            root.join("lib/numbers.liy"),
            "module app.util;\nfn answer() -> Int { 42 }\n",
        )
        .expect("write util");
        fs::write(
            root.join("main.liy"),
            "module app.main;\nimport app.util;\nfn main() -> Int { answer() }\n",
        )
        .expect("write main");
        fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o000))
            .expect("lock dir");

        let loaded = load_entry(&root.join("main.liy"));
        fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o755))
            .expect("unlock dir");
        let loaded = loaded.expect("load must not fail on an unreadable sibling directory");
        assert!(
            loaded.diagnostics.is_empty(),
            "diags={:#?}",
            loaded.diagnostics
        );
        assert_eq!(loaded.module_order.len(), 2);
    }
}
