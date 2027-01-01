//! `#[unstable]`: the parts of `std` that can change in each version of the compiler. The
//! promise about compatibility does not cover them (`docs/compatibility-migration-policy.md`).
//!
//! A package with the promise of version 1.0 (see [`crate::language`]) names each unstable
//! part that it uses, in `unstable = ["std.concurrent.select_any"]` of `liyana.toml`. Another use
//! is `E6010`. The search is the one of the editor (`crate::lsp_names`), so it knows methods,
//! aliases and variables with the same name. It costs nothing for a program that loads no
//! module of `std` with such a part.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::ast::{self, Attribute};
use crate::diagnostics::Diagnostic;
use crate::driver::FrontendOutput;
use crate::language;
use crate::lsp_names::{files_of_items, Names};
use crate::package_loader::Sources;
use crate::package_workflow::{read_manifest, Manifest};
use crate::parser;
use crate::project_files::ProjectFile;
use crate::project_root::find_manifest_root;
use crate::source_files::names_of;
use crate::span::Span;
use crate::toolchain::default_std_root_for_tools;

pub(crate) const UNSTABLE: &str = "unstable";

/// What the documents and the editor say about such a part.
pub(crate) const MEANING: &str =
    "It can change or go away in each version: the promise about compatibility does not cover it.";

/// Whether the attributes of a declaration say that it can change.
pub(crate) fn is_unstable(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| attr.name == UNSTABLE)
}

/// The mark as it is written before a signature: `#[unstable] `. Empty without it.
pub(crate) fn written_before_signature(attrs: &[Attribute]) -> String {
    match is_unstable(attrs) {
        true => format!("#[{UNSTABLE}] "),
        false => String::new(),
    }
}

/// A name of `std` that a program uses only with `unstable = [..]`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Part {
    /// The number of the item in the program or in the file.
    item: usize,
    /// The word in the source.
    word: String,
    /// What a package writes to allow it: `std.trial.Plan`, `std.trial.Way.turns`. The
    /// methods and variants of an unstable type have the name of the type.
    path: String,
    /// Where the declaration is in its file.
    span: Span,
}

/// The unstable parts of an item of the module `module`.
fn parts_of(item: usize, declared: &ast::Item, module: &str, types: &BTreeSet<&str>) -> Vec<Part> {
    let part = |word: &str, owner: Option<&str>, span: Span| Part {
        item,
        word: word.to_string(),
        path: match owner {
            Some(owner) => format!("{module}.{owner}"),
            None => format!("{module}.{word}"),
        },
        span,
    };
    let members = |owner: &str, methods: &[ast::Function], is_marked: bool| -> Vec<Part> {
        let found = methods.iter().filter_map(|method| {
            let word = method.name.rsplit("::").next().unwrap_or(&method.name);
            let word = ast::decode_internal_const(word).unwrap_or(word);
            if is_marked {
                return Some(part(word, Some(owner), method.span));
            }
            let own = part(word, Some(&format!("{owner}.{word}")), method.span);
            is_unstable(&method.attrs).then_some(own)
        });
        found.collect()
    };
    match declared {
        ast::Item::Function(it) if is_unstable(&it.attrs) => {
            let name = ast::decode_internal_type_alias(&it.name)
                .or_else(|| ast::decode_internal_const(&it.name))
                .unwrap_or(&it.name);
            vec![part(name, None, it.span)]
        }
        ast::Item::Struct(it) if is_unstable(&it.attrs) => vec![part(&it.name, None, it.span)],
        ast::Item::Enum(it) if is_unstable(&it.attrs) => {
            let variants = it.variants.iter();
            let variants =
                variants.map(|variant| part(&variant.name, Some(&it.name), variant.span));
            std::iter::once(part(&it.name, None, it.span))
                .chain(variants)
                .collect()
        }
        ast::Item::Trait(it) => {
            let is_marked = is_unstable(&it.attrs);
            let own = is_marked.then(|| part(&it.name, None, it.span));
            let members = members(&it.name, &it.methods, is_marked);
            own.into_iter().chain(members).collect()
        }
        ast::Item::Impl(it) if it.is_inherent => {
            let owner = it.trait_name.as_str();
            members(owner, &it.methods, types.contains(owner))
        }
        _ => Vec::new(),
    }
}

/// The unstable structs and enums among `items`.
fn unstable_types<'a>(items: impl IntoIterator<Item = &'a ast::Item>) -> BTreeSet<&'a str> {
    let names = items.into_iter().filter_map(|item| match item {
        ast::Item::Struct(it) => is_unstable(&it.attrs).then_some(it.name.as_str()),
        ast::Item::Enum(it) => is_unstable(&it.attrs).then_some(it.name.as_str()),
        _ => None,
    });
    names.collect()
}

/// The unstable parts of the modules of `std` that the program loads.
fn parts_of_program(front: &FrontendOutput) -> Vec<Part> {
    let mut items_of: BTreeMap<String, Vec<(usize, &ast::Item)>> = BTreeMap::new();
    for (index, item) in front.ast.items.iter().enumerate() {
        let module = front.item_modules.get(index).and_then(Option::as_ref);
        let module = module.or(front.ast.module.as_ref().map(|it| &it.path));
        if let Some(module) = module.filter(|path| path.first().is_some_and(|it| it == "std")) {
            let items = items_of.entry(module.join(".")).or_default();
            items.push((index, item));
        }
    }
    let mut parts = Vec::new();
    for (module, items) in items_of {
        let types = unstable_types(items.iter().map(|(_, item)| *item));
        for (index, item) in items {
            parts.extend(parts_of(index, item, &module, &types));
        }
    }
    parts
}

/// The package that a file belongs to.
struct Package {
    folder: PathBuf,
    /// `None` for a file outside of a package.
    manifest: Option<Manifest>,
}

impl Package {
    fn of(file: &Path) -> Self {
        let folder = find_manifest_root(file);
        let manifest = folder
            .as_deref()
            .and_then(|folder| read_manifest(folder).ok().flatten());
        Package {
            folder: folder.unwrap_or_default(),
            manifest,
        }
    }

    /// Whether the package has to name the unstable parts that it uses.
    fn has_promise(&self, aic: &str) -> bool {
        let language = self
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.language);
        language.is_some() || language::is_promised(aic)
    }

    fn allowed(&self) -> impl Iterator<Item = &(String, Span)> {
        let manifest = self.manifest.iter();
        manifest.flat_map(|manifest| &manifest.unstable)
    }

    fn allows(&self, path: &str) -> bool {
        self.allowed().any(|(name, _)| contains(name, path))
    }

    fn error(&self, path: &str, file: &str, place: Span) -> Diagnostic {
        let message = format!("`{path}` is unstable: it can change or go away in each version");
        let help = match &self.manifest {
            Some(_) => {
                let names = self.allowed().map(|(name, _)| name.as_str());
                let names: Vec<_> = names
                    .chain([path])
                    .map(|name| format!("\"{name}\""))
                    .collect();
                let names = names.join(", ");
                format!("to use it all the same, write `unstable = [{names}]` in `[package]` of `liyana.toml`")
            }
            None => "only a package can use it: `liyana init` starts one".to_string(),
        };
        Diagnostic::error("E6010", message, file, place).with_help(help)
    }
}

/// Whether `name` is the part `path`, or a module or type with it.
fn contains(name: &str, path: &str) -> bool {
    let rest = path.strip_prefix(name);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Reports the unstable parts of `std` that a package uses without their names in `liyana.toml`,
/// and the names there that do nothing. The program must have no errors.
pub(crate) fn check(front: FrontendOutput, sources: &Sources) -> FrontendOutput {
    check_for(language::AIC, front, sources)
}

/// [`check`] with the rules of the version `aic` of the compiler.
fn check_for(aic: &str, mut front: FrontendOutput, sources: &Sources) -> FrontendOutput {
    let parts = parts_of_program(&front);
    let entry = Package::of(Path::new(&front.file));
    let useless = useless_names(&entry, &parts);
    front.diagnostics.extend(useless);
    if parts.is_empty() {
        return front;
    }

    // The files of the packages, as the program names them.
    let files = files_of_items(&front);
    let mut shown = BTreeMap::new();
    let mut packages = BTreeMap::new();
    for module in front.resolution.module_packages.keys() {
        let file = front.module_files.get(module).unwrap_or(&front.file);
        let path = crate::machine_paths::canonical_machine_path_buf(Path::new(file));
        let package = Package::of(&path);
        if package.has_promise(aic) {
            shown.insert(path.clone(), file.clone());
            packages.insert(path, package);
        }
    }
    packages.retain(|file, _| files.contains(file));
    if packages.is_empty() {
        return front;
    }

    let searched: Vec<PathBuf> = packages.keys().cloned().collect();
    let mut names = Names::of_program(front, sources.clone());
    let mut found = BTreeMap::new();
    for part in parts {
        names.look_for(&part.word);
        let Some(place) = names.declaration(part.item, &part.word, part.span) else {
            continue;
        };
        for at in names.uses(&place.file, place.start, &searched) {
            if let Some(package) = packages.get(&at.place.file) {
                if !package.allows(&part.path) {
                    let span = Span::new(at.place.start, at.end);
                    let error = package.error(&part.path, &shown[&at.place.file], span);
                    found.insert(at.place, error);
                }
            }
        }
    }
    let mut front = names.into_program().expect("the program of `of_program`");
    front.diagnostics.extend(found.into_values());
    front
}

/// A warning for each name in `unstable = [..]` that is no unstable part of `std`.
fn useless_names(package: &Package, parts: &[Part]) -> Vec<Diagnostic> {
    let file = ProjectFile::Manifest.path_in(&package.folder);
    let useless = package.allowed().filter(|(name, _)| {
        !parts.iter().any(|part| contains(name, &part.path)) && !is_unstable_in_std(name)
    });
    let warning = |(name, span): &(String, Span)| {
        let message = format!("`{name}` is no unstable part of `std`: this name does nothing");
        Diagnostic::warning("E2137", message, &file.to_string_lossy(), *span)
            .with_help("remove it: a part without `#[unstable]` needs no line")
    };
    useless.map(warning).collect()
}

/// Whether `name` is an unstable part of a module that the program does not load.
fn is_unstable_in_std(name: &str) -> bool {
    let Ok(root) = default_std_root_for_tools() else {
        // Without the source of `std`, nothing says that the name is wrong.
        return true;
    };
    let Some(path) = name.strip_prefix("std.") else {
        return false;
    };
    let segments: Vec<&str> = path.split('.').collect();
    (1..=segments.len()).any(|length| {
        let names = names_of(&segments[..length].join("/")).map(|name| root.join(name));
        let Some(file) = names.into_iter().find(|file| file.is_file()) else {
            return false;
        };
        let Ok(text) = std::fs::read_to_string(&file) else {
            return false;
        };
        let (program, _) = parser::parse(&text, &file.to_string_lossy());
        let items = program.map(|program| program.items).unwrap_or_default();
        let types = unstable_types(&items);
        let module = format!("std.{}", segments[..length].join("."));
        let mut parts = items
            .iter()
            .flat_map(|item| parts_of(0, item, &module, &types));
        parts.any(|part| contains(name, &part.path))
    })
}
