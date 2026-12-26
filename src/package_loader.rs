use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast;
use crate::diagnostics::{Diagnostic, DiagnosticError};
use crate::impl_heads;
use crate::machine_paths;
use crate::package_workflow::{is_hidden, resolve_dependency_context, PackageOptions};
use crate::parser;
use crate::project_root::{find_project_root, project_dir};
use crate::span::Span;
use crate::std_policy::help_for_removed_module;
use crate::toolchain;
use crate::type_names;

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
    match load(input, options, sources) {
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

/// Checks that the file or the folder that a command got is there.
pub fn check_input(input: &Path) -> Result<(), DiagnosticError> {
    if input.exists() {
        return Ok(());
    }
    let shown = input.to_string_lossy();
    let message = format!("there is no file or folder `{shown}`");
    let error = Diagnostic::error("E2131", message, &shown, Span::new(0, 0));
    let help = "the path is relative to the folder in which `aic` runs";
    Err(match input.is_relative() {
        true => error.with_help(help).into(),
        false => error.into(),
    })
}

/// The error for an `input` without the file `entry` of its program.
fn missing_program(input: &Path, entry: &Path) -> DiagnosticError {
    if let Err(error) = check_input(input) {
        return error;
    }
    let manifest = input.join("aic.toml");
    let main = entry.strip_prefix(input).unwrap_or(entry).display();
    let (file, message, help) = if manifest.exists() {
        (
            manifest.as_path(),
            format!("the package has no file `{main}`"),
            "`main` in `[package]` names the file of the program; `src/main.aic` is the default",
        )
    } else {
        (
            input,
            format!(
                "there is no program in `{}`: it has no `aic.toml` and no `{main}`",
                input.display()
            ),
            "name a file with the ending `.aic`, or start a project with `aic init`",
        )
    };
    Diagnostic::error("E2131", message, &file.to_string_lossy(), Span::new(0, 0))
        .with_help(help)
        .into()
}

fn load(
    input: &Path,
    options: LoadOptions,
    sources: &Sources,
) -> anyhow::Result<PackageLoadResult> {
    let entry = resolve_entry_path(input)?;
    if !entry.is_file() && !sources.contains_key(&canonical_or_self(entry.clone())) {
        return Err(missing_program(input, &entry).into());
    }
    let project_root = find_project_root(&entry);
    let dependency_context = resolve_dependency_context(
        &project_root,
        PackageOptions {
            offline: options.offline,
        },
    )?;
    let is_incomplete = dependency_context.is_incomplete;
    let mut loader = Loader::new(
        project_dir(&project_root).to_path_buf(),
        entry,
        dependency_context.roots,
        dependency_context.source_roots,
        sources,
    );
    loader.diagnostics.extend(dependency_context.diagnostics);
    loader.is_incomplete = is_incomplete;
    loader.index_dependency_roots();
    loader.visit_entry()?;
    loader.check_std();
    Ok(loader.finish())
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
    module_roots: Vec<PathBuf>,
    project_excluded_roots: Vec<PathBuf>,
    parse_cache: BTreeMap<PathBuf, ParsedModule>,
    /// `std.iterator` as in its file, while `parse_cache` has it without its parts about
    /// the [`COLLECTIONS`].
    whole_iterator: Option<(PathBuf, ast::Program)>,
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
    // Package roots (the project root and every dependency root) with their
    // package names, deepest first.
    package_roots: Vec<(PathBuf, String)>,
    // Name of the project's own package; also used for loaded files outside
    // every package root.
    root_package: String,
}

impl<'a> Loader<'a> {
    fn new(
        project_root: PathBuf,
        entry_path: PathBuf,
        module_roots: Vec<PathBuf>,
        project_excluded_roots: Vec<PathBuf>,
        sources: &'a Sources,
    ) -> Self {
        let mut project_excluded_roots = project_excluded_roots
            .into_iter()
            .map(canonical_or_self)
            .collect::<Vec<_>>();
        project_excluded_roots.sort();
        project_excluded_roots.dedup();
        let module_roots = module_roots
            .into_iter()
            .map(canonical_or_self)
            .collect::<Vec<_>>();
        let (root_package, package_roots) =
            package_names(&project_root, &module_roots, &project_excluded_roots);

        Self {
            sources,
            project_root,
            entry_path: canonical_or_self(entry_path),
            module_roots,
            project_excluded_roots,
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
            package_roots,
            root_package,
        }
    }

    /// Package of a loaded file: the package whose root is the deepest one
    /// containing the file, otherwise the project's own package.
    fn package_for_file(&self, file: &Path) -> String {
        self.package_roots
            .iter()
            .find(|(root, _)| file.starts_with(root))
            .map(|(_, name)| name.clone())
            .unwrap_or_else(|| self.root_package.clone())
    }

    fn finish(self) -> PackageLoadResult {
        let module_order = self
            .ordered
            .iter()
            .filter_map(|path| self.module_path_by_file.get(path).cloned())
            .collect::<Vec<_>>();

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
        let parsed_module_count = self.parse_cache.len();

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

    /// Indexes the source roots of resolved package dependencies. These are
    /// bounded package trees, so they are indexed up front.
    fn index_dependency_roots(&mut self) {
        let mut roots = self.module_roots.clone();
        roots.sort();
        roots.dedup();
        for root in roots {
            self.index_root(&root, &[]);
        }
    }

    /// Indexes every module declared under the project root. Runs at most once,
    /// and only when an import needs it: checking a standalone file that imports
    /// nothing outside std never walks the directory it lives in.
    fn ensure_project_indexed(&mut self) {
        if self.project_indexed {
            return;
        }
        self.project_indexed = true;
        let root = self.project_root.clone();
        let exclusions = self.project_excluded_roots.clone();
        self.index_root(&root, &exclusions);
    }

    fn index_root(&mut self, root: &Path, exclusions: &[PathBuf]) {
        let mut files = Vec::new();
        collect_aic_files(root, &mut files);
        // A file that is not written yet.
        let is_new = |file: &&PathBuf| file.starts_with(root) && !file.exists();
        files.extend(self.sources.keys().filter(is_new).cloned());
        let files = files
            .into_iter()
            .map(canonical_or_self)
            .filter(|file| exclusions.is_empty() || !path_matches_any_root(file, exclusions))
            .collect::<BTreeSet<_>>();

        for file in files {
            // Unreadable files cannot be imported; skip them instead of failing
            // the whole load because of an unrelated file.
            if self.ensure_parsed(&file).is_err() {
                continue;
            }
            let declared = self
                .parse_cache
                .get(&file)
                .and_then(|parsed| parsed.program.as_ref())
                .and_then(|program| program.module.as_ref())
                .map(|module| (module.path.clone(), module.span));
            if let Some((module_path, span)) = declared {
                self.register_module(&module_path, &file, span);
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
        let path = self.module_index.get(key)?.clone();
        if let Some(duplicates) = self.duplicate_modules.get(key) {
            if self.reported_duplicates.insert(key.to_string()) {
                for (duplicate, span) in duplicates {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E2105",
                            format!("duplicate module declaration '{}'", key),
                            &machine_paths::normalize_separators_path(duplicate),
                            *span,
                        )
                        .with_help(format!(
                            "module '{}' is already declared in {}",
                            key,
                            path.display()
                        )),
                    );
                }
            }
        }
        Some(path)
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
            parsed.program = Some(program);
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
        let parsed = self.parse_cache.get_mut(path);
        let program = parsed.and_then(|parsed| parsed.program.as_mut());
        let Some(program) = program.filter(|program| {
            let module = program.module.as_ref();
            module.is_some_and(|module| module.path.join(".") == ITERATOR_MODULE)
        }) else {
            return;
        };
        let whole = program.clone();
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
                help: "remove the file, or give its module another name; to work on the standard library itself, set `AIC_STD_ROOT` to its folder",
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

    fn merge_program(&self) -> MergedProgram {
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

        let mut merged_items = Vec::new();
        let mut item_modules = Vec::new();
        let mut merged_imports: BTreeMap<String, ast::ImportDecl> = BTreeMap::new();
        let mut module_imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut module_files: BTreeMap<String, String> = BTreeMap::new();
        let mut module_packages: BTreeMap<String, String> = BTreeMap::new();
        for path in &self.ordered {
            if let Some(parsed) = self.parse_cache.get(path) {
                if let Some(program) = &parsed.program {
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
                    merged_items.extend(program.items.clone());
                    for _ in &program.items {
                        item_modules.push(program.module.as_ref().map(|m| m.path.clone()));
                    }
                }
            }
        }

        (
            Some(ast::Program {
                module: entry_program.module.clone(),
                imports: merged_imports.into_values().collect(),
                items: merged_items,
                span: entry_program.span,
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
                        "rename the module: only the standard library that this compiler uses has modules `std.*`, and never a folder of a project or a package. To work on that library, set `AIC_STD_ROOT` to its folder",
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

    /// Whether a file is on the disk, or has a text before it is written.
    fn has_file(&self, path: &Path) -> bool {
        path.is_file() || self.sources.contains_key(path)
    }

    /// The file of a module of `std`.
    fn std_file(&mut self, path: &[String]) -> anyhow::Result<Option<PathBuf>> {
        if path.len() < 2 {
            return Ok(None);
        }
        if let Some(file) = self.std_files.get(path) {
            return Ok(Some(file.clone()));
        }
        let name = format!("{}.aic", path[1..].join("/"));
        let file = toolchain::std_file(&name, |file| self.has_file(file))?;
        if let Some(file) = &file {
            self.std_files.insert(path.to_vec(), file.clone());
        }
        Ok(file)
    }

    /// A file of the project or of a dependency that declares a module which `std` has too.
    /// Nothing uses it.
    fn own_file_of_std_module(&mut self) -> Option<(String, PathBuf)> {
        for (path, used) in self.std_files.clone() {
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

    fn conventional_candidates(&self, path: &[String]) -> Vec<PathBuf> {
        let rel = format!("{}.aic", path.join("/"));
        vec![
            self.project_root.join(&rel),
            self.project_root.join("src").join(&rel),
        ]
    }

    /// Resolves `import a.b;` to `a/b.aic` or `src/a/b.aic` under the project
    /// root without scanning the project, when that file declares `module a.b;`.
    fn conventional_module_file(&mut self, path: &[String]) -> Option<PathBuf> {
        for candidate in self.conventional_candidates(path) {
            if !self.has_file(&candidate) {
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
                return Some(canonical);
            }
        }
        None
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
        let source = match self.sources.get(&canonical) {
            Some(source) => source.clone(),
            None => fs::read_to_string(&canonical)?,
        };
        let parse_label = machine_paths::normalize_separators_path(&canonical);
        let (program, diagnostics) = parser::parse(&source, &parse_label);
        self.parse_cache.insert(
            canonical,
            ParsedModule {
                program,
                diagnostics,
                names_collections: names_collections(&source),
            },
        );
        Ok(())
    }
}

/// The file that a program starts with: `input` itself, or the main file of
/// the project in that folder.
pub(crate) fn resolve_entry_path(input: &Path) -> anyhow::Result<PathBuf> {
    if input.is_dir() {
        if let Some(manifest) = crate::package_workflow::read_manifest(input)? {
            return Ok(input.join(manifest.main));
        }
        return Ok(input.join("src/main.aic"));
    }
    Ok(input.to_path_buf())
}

/// Recursively collects `.aic` files under `root` for module indexing.
///
/// Hidden files and directories (`.git`, `.aic-cache`, ...), `target` and `node_modules`
/// are skipped. Unreadable directories are skipped instead of failing the load,
/// and symlinked directories are visited at most once so link cycles terminate.
pub(crate) fn collect_aic_files(root: &Path, out: &mut Vec<PathBuf>) {
    let mut visited_dirs = BTreeSet::new();
    collect_aic_files_inner(root, out, &mut visited_dirs);
}

fn collect_aic_files_inner(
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
            collect_aic_files_inner(&path, out, visited_dirs);
            continue;
        }

        if path.extension().and_then(|e| e.to_str()) == Some("aic") {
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
/// A package is named by `[package] name` in its `aic.toml`, or by its root
/// directory when it has none (a project checked without `aic.toml` is one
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
        let name = crate::package_workflow::read_manifest(root)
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

    use super::{load_entry, load_entry_with_options, LoadOptions, COLLECTIONS, ITERATOR_MODULE};

    #[test]
    fn loads_multi_file_package_deterministically() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();

        fs::create_dir_all(root.join("src")).expect("mkdir src");
        fs::write(
            root.join("aic.toml"),
            "[package]\nname = \"demo\"\nmain = \"src/main.aic\"\n",
        )
        .expect("write manifest");

        fs::write(
            root.join("src/main.aic"),
            "module app.main;\nimport app.math;\nfn main() -> Int { add(1, 2) }\n",
        )
        .expect("write main");

        fs::write(
            root.join("src/math.aic"),
            "module app.math;\nfn add(x: Int, y: Int) -> Int { x + y }\n",
        )
        .expect("write math");

        let loaded = load_entry(&root.join("src/main.aic")).expect("load package");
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
            root.join("aic.toml"),
            "[package]\nname = \"demo\"\nmain = \"src/main.aic\"\n",
        )
        .expect("write manifest");
        fs::write(
            root.join("src/main.aic"),
            "module app.main;\nimport std.hack;\nfn main() -> Int { 0 }\n",
        )
        .expect("write main");
        // Found by the conventional path lookup, but not under a std root.
        fs::create_dir_all(root.join("src/std")).expect("mkdir src/std");
        fs::write(
            root.join("src/std/hack.aic"),
            "module std.hack;\nfn f() -> Int { 1 }\n",
        )
        .expect("write hack");
        let loaded = load_entry(&root.join("src/main.aic")).expect("load package");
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
            root.join("src/main.aic"),
            "module std.main;\nfn main() -> Int { 0 }\n",
        )
        .expect("write main");
        let loaded = load_entry(&root.join("src/main.aic")).expect("load package");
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
            let loaded = load_entry(&root.join("app/src/main.aic")).expect("load package");
            let found = loaded.diagnostics.iter();
            let found = found.map(|it| (it.code.clone(), it.message.clone(), it.is_error()));
            (found.collect::<Vec<_>>(), loaded.module_files)
        };
        let reserved = |module: &str| {
            let message = format!("module name '{module}' is reserved for the standard library");
            ("E1314".to_string(), message, true)
        };
        let manifest = "[package]\nname = \"app\"\nmain = \"src/main.aic\"\n";
        write("app/aic.toml", manifest);
        let peek = "module std.peek;\npub fn at() -> Int { 1 }\n";
        let main = "module app.main;\nimport std.peek;\nfn main() -> Int { peek.at() }\n";
        write("app/src/main.aic", main);

        for file in ["app/std/peek.aic", "app/src/std/peek.aic", "app/src/x.aic"] {
            write(file, peek);
            assert_eq!(errors().0, [reserved("std.peek")], "{file}");
            fs::remove_file(root.join(file)).expect("remove file");
        }

        let with_dependency =
            format!("{manifest}\n[dependencies]\nlib = {{ path = \"../lib\" }}\n");
        write("app/aic.toml", &with_dependency);
        let library = "[package]\nname = \"lib\"\nmain = \"src/main.aic\"\n";
        write("lib/aic.toml", library);
        write("lib/src/main.aic", "module lib.main;\n");
        for file in ["lib/std/peek.aic", "lib/src/std/peek.aic"] {
            write(file, peek);
            assert_eq!(errors().0, [reserved("std.peek")], "{file}");
            fs::remove_file(root.join(file)).expect("remove file");
        }

        // A file with the name of a module that `std` has takes the place of none.
        let main = "module app.main;\nimport std.math;\nfn main() -> Int { math.abs(1) }\n";
        write("app/src/main.aic", main);
        write("lib/std/math.aic", "module std.math;\n");
        write("app/std/math.aic", "module std.math;\n");
        for file in ["app/std/math.aic", "lib/std/math.aic"] {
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
            root.join("aic.toml"),
            "[package]\nname = \"app\"\nmain = \"src/main.aic\"\n\n[dependencies]\nutil = { path = \"deps/util\" }\n",
        )
        .expect("write manifest");
        fs::write(
            root.join("deps/util/aic.toml"),
            "[package]\nname = \"util\"\nmain = \"src/math.aic\"\n",
        )
        .expect("write dep manifest");
        fs::write(
            root.join("deps/util/src/math.aic"),
            "module util.math;\npub fn add(x: Int, y: Int) -> Int { x + y }\n",
        )
        .expect("write dep");
        fs::write(
            root.join("src/helper.aic"),
            "module app.helper;\npub(crate) fn two() -> Int { 2 }\n",
        )
        .expect("write helper");
        fs::write(
            root.join("src/main.aic"),
            "module app.main;\nimport app.helper;\nimport util.math;\nimport std.io;\nfn main() -> Int { math.add(helper.two(), 1) }\n",
        )
        .expect("write main");

        let loaded = load_entry(&root.join("src/main.aic")).expect("load package");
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
            root.join("main.aic"),
            "module app.main;\nimport app.lib.util;\nfn main() -> Int { util.f() }\n",
        )
        .expect("write main");
        fs::write(
            root.join("lib/util.aic"),
            "module app.lib.util;\npub(crate) fn f() -> Int { 1 }\n",
        )
        .expect("write util");

        let loaded = load_entry(&root.join("main.aic")).expect("load");
        assert!(
            loaded.diagnostics.is_empty(),
            "diags={:#?}",
            loaded.diagnostics
        );
        // Without `aic.toml` the package is named after the entry directory.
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
            root.join("src/main.aic"),
            "module app.main;\nimport app.missing;\nfn main() -> Int { 0 }\n",
        )
        .expect("write main");

        let loaded = load_entry(&root.join("src/main.aic")).expect("load package");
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
            root.join("src/main.aic"),
            r#"module app.main;
import app.a;
import app.b;

fn main() -> Int { 0 }
"#,
        )
        .expect("write main");

        fs::write(
            root.join("src/a.aic"),
            r#"module app.a;
import app.b;

fn a() -> Int { 1 }
"#,
        )
        .expect("write a");

        fs::write(
            root.join("src/b.aic"),
            r#"module app.b;
import app.a;

fn b() -> Int { 2 }
"#,
        )
        .expect("write b");

        let loaded = load_entry(&root.join("src/main.aic")).expect("load package");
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
            root.join("aic.toml"),
            r#"[package]
name = "app"
main = "src/main.aic"

[dependencies]
util = { path = "deps/util" }
"#,
        )
        .expect("write app manifest");

        fs::write(
            root.join("src/main.aic"),
            "module app.main;\nimport util.math;\nfn main() -> Int { util_answer() }\n",
        )
        .expect("write app main");

        fs::write(
            root.join("deps/util/aic.toml"),
            r#"[package]
name = "util"
main = "src/math.aic"
"#,
        )
        .expect("write dep manifest");

        fs::write(
            root.join("deps/util/src/math.aic"),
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
        fs::write(root.join("broken.aic"), "trait T { fn f( ").expect("write broken");
        fs::write(
            root.join("dup_a.aic"),
            "module app.dup;\nfn a() -> Int { 1 }\n",
        )
        .expect("write dup a");
        fs::write(
            root.join("dup_b.aic"),
            "module app.dup;\nfn b() -> Int { 2 }\n",
        )
        .expect("write dup b");
        fs::write(root.join("not_utf8.aic"), [0xff_u8, 0xfe, 0x00, 0x41]).expect("write bytes");
        for idx in 0..count {
            fs::write(
                root.join(format!("scratch/nested/p{idx}.aic")),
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
        fs::write(root.join("one.aic"), "fn main() -> Int { 0 }\n").expect("write entry");

        let loaded = load_entry(&root.join("one.aic")).expect("load");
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
            root.join("io.aic"),
            "import std.io;\nfn main() -> Int effects { io } capabilities { io } { print_int(1); 0 }\n",
        )
        .expect("write entry");

        let loaded = load_entry(&root.join("io.aic")).expect("load");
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
            let main = dir.path().join("main.aic");
            fs::write(&main, source).expect("write main");
            fs::write(dir.path().join("other.aic"), other).expect("write other");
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
            root.join("app/util.aic"),
            "module app.util;\nfn answer() -> Int { 42 }\n",
        )
        .expect("write util");
        fs::write(
            root.join("main.aic"),
            "module app.main;\nimport app.util;\nfn main() -> Int { answer() }\n",
        )
        .expect("write main");

        let loaded = load_entry(&root.join("main.aic")).expect("load");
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
            root.join("lib/helpers/numbers.aic"),
            "module app.util;\nfn answer() -> Int { 42 }\n",
        )
        .expect("write util");
        fs::write(
            root.join("main.aic"),
            "module app.main;\nimport app.util;\nfn main() -> Int { answer() }\n",
        )
        .expect("write main");

        let loaded = load_entry(&root.join("main.aic")).expect("load");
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
            root.join("main.aic"),
            "module app.main;\nimport app.dup;\nfn main() -> Int { a() }\n",
        )
        .expect("write main");
        fs::write(
            root.join("other.aic"),
            "module app.other;\nimport app.dup;\nfn other() -> Int { 0 }\n",
        )
        .expect("write other");

        let loaded = load_entry(&root.join("main.aic")).expect("load");
        assert_eq!(
            codes(&loaded),
            vec!["E2105"],
            "diags={:#?}",
            loaded.diagnostics
        );
        let diag = &loaded.diagnostics[0];
        assert!(diag.message.contains("app.dup"), "diag={diag:#?}");
        assert!(
            diag.spans[0].file.ends_with("dup_b.aic"),
            "duplicate should point at the later declaration: {diag:#?}"
        );
    }

    #[test]
    fn entry_module_shadows_other_declarations_of_its_name() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        // `aic test` checks a copy of a test file that declares the same module
        // as the original; the entry must not be reported as a duplicate.
        fs::create_dir_all(root.join(".aic-cache/harness")).expect("mkdir cache");
        fs::write(
            root.join("aic.toml"),
            "[package]\nname = \"demo\"\nmain = \"copy.aic\"\n",
        )
        .expect("write manifest");
        fs::write(
            root.join("copy.aic"),
            "module app.main;\nfn copy() -> Int { 0 }\n",
        )
        .expect("write original");
        fs::write(
            root.join("util.aic"),
            "module helpers.util;\nfn one() -> Int { 1 }\n",
        )
        .expect("write util");
        let entry = root.join(".aic-cache/harness/main.aic");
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
    fn unresolved_import_still_reports_e2100_after_project_scan() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        write_hostile_siblings(root, 5);
        fs::write(
            root.join("main.aic"),
            "module app.main;\nimport app.nowhere;\nfn main() -> Int { 0 }\n",
        )
        .expect("write main");

        let loaded = load_entry(&root.join("main.aic")).expect("load");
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
        fs::write(root.join("locked/x.aic"), "module locked.x;\n").expect("write locked");
        fs::create_dir_all(root.join("lib")).expect("mkdir lib");
        std::os::unix::fs::symlink(root, root.join("lib/loop")).expect("symlink loop");
        fs::write(
            root.join("lib/numbers.aic"),
            "module app.util;\nfn answer() -> Int { 42 }\n",
        )
        .expect("write util");
        fs::write(
            root.join("main.aic"),
            "module app.main;\nimport app.util;\nfn main() -> Int { answer() }\n",
        )
        .expect("write main");
        fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o000))
            .expect("lock dir");

        let loaded = load_entry(&root.join("main.aic"));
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
