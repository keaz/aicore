//! The programs that `aic check <folder>` checks for a package.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::machine_paths::canonical_machine_path;
use crate::package_loader::{collect_aic_files, resolve_entry_path};
use crate::package_workflow::read_manifest;
use crate::parser;

/// Runs `check` for the main file of the package in the folder `root`, and then for each file
/// under its `src` that no checked program has. So an error in a file that `main` does not
/// import is found, and a library needs no main file.
///
/// `check` returns the `module_files` of the program.
///
/// Without `aic.toml` only the main file is checked: a file in another folder would have
/// another project root, and would not find its imports.
pub fn check_package(
    root: &Path,
    mut check: impl FnMut(&Path) -> anyhow::Result<BTreeMap<String, String>>,
) -> anyhow::Result<()> {
    let Ok(manifest) = read_manifest(root) else {
        // The check of the folder reports the line of `aic.toml` that is wrong.
        return check(root).map(drop);
    };
    let mut checked = BTreeSet::new();
    let main = resolve_entry_path(root)?;
    let mut files = match manifest {
        Some(_) => files_of_package(root),
        None => Vec::new(),
    };
    let is_library = main == root.join("src/main.aic") && !main.exists() && !files.is_empty();
    if !is_library {
        checked.insert(canonical_machine_path(&main));
        checked.extend(check(root)?.into_values());
    }
    files.retain(|file| !checked.contains(&canonical_machine_path(file)));
    for file in imported_last(files) {
        if checked.insert(canonical_machine_path(&file)) {
            checked.extend(check(&file)?.into_values());
        }
    }
    Ok(())
}

/// The files under `src`, without those of another package in a folder there.
fn files_of_package(root: &Path) -> Vec<PathBuf> {
    let src = root.join("src");
    let mut files = Vec::new();
    collect_aic_files(&src, &mut files);
    files.retain(|file| {
        let mut folders = file.ancestors().skip(1).take_while(|folder| *folder != src);
        !folders.any(|folder| folder.join("aic.toml").exists())
    });
    files
}

/// The files that no other one imports come first. Their programs have most of the others,
/// which then need no check of their own.
fn imported_last(files: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut imported = BTreeSet::new();
    let modules = files.into_iter().map(|file| {
        let source = fs::read_to_string(&file).unwrap_or_default();
        let program = parser::parse(&source, "").0;
        let module = program.and_then(|program| {
            imported.extend(program.imports.into_iter().map(|import| import.path));
            program.module
        });
        (file, module)
    });
    let modules = modules.collect::<Vec<_>>();
    let (last, first): (Vec<_>, Vec<_>) = modules.into_iter().partition(|(_, module)| {
        let path = module.as_ref().map(|module| &module.path);
        path.is_some_and(|path| imported.contains(path))
    });
    first
        .into_iter()
        .chain(last)
        .map(|(file, _)| file)
        .collect()
}
