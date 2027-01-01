//! The programs that `liyana check <folder>` checks for a package.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::diagnostics::Diagnostic;
use crate::machine_paths::{canonical_machine_path, canonical_machine_path_buf};
use crate::package_loader::{collect_sources, is_there, resolve_entry_path, source_text, Sources};
use crate::package_workflow::{read_manifest, workspace_build_plan};
use crate::parser;
use crate::project_files::ProjectFile;
use crate::source_files::MAIN_FILES;
use crate::spec_files::is_spec_file;

/// The folders of the packages that `liyana check` checks for the folder `root`: the members of a
/// workspace, or the folder itself. The error is about the workspace.
pub fn packages_of(root: &Path) -> Result<Vec<PathBuf>, Diagnostic> {
    let plan = workspace_build_plan(root)?;
    Ok(match plan {
        Some(plan) => plan.members.into_iter().map(|it| it.root).collect(),
        None => vec![root.to_path_buf()],
    })
}

/// Runs `check` for the main file of the package in the folder `root`, and then for each file
/// under its `src` that no checked program has. So an error in a file that `main` does not
/// import is found, and a library needs no main file.
///
/// `check` returns the `module_files` of the program. `sources` has the texts of the files
/// that are not the ones on the disk, also of files that are not there.
///
/// Without `liyana.toml` only the main file is checked: a file in another folder would have
/// another project root, and would not find its imports.
pub fn check_package(
    root: &Path,
    sources: &Sources,
    mut check: impl FnMut(&Path) -> anyhow::Result<BTreeMap<String, String>>,
) -> anyhow::Result<()> {
    check_package_entries(root, sources, |file, _| check(file))
}

/// Like [`check_package`]. The second argument to the callback says when
/// there can be no further entries of this package. In that case even the
/// last user of a shared tree can take its items by value.
pub fn check_package_entries(
    root: &Path,
    sources: &Sources,
    mut check: impl FnMut(&Path, bool) -> anyhow::Result<BTreeMap<String, String>>,
) -> anyhow::Result<()> {
    let Ok(manifest) = read_manifest(root) else {
        // The check of the folder reports the line of `liyana.toml` that is wrong.
        return check(root, true).map(drop);
    };
    let mut checked = BTreeSet::new();
    let main = resolve_entry_path(root, sources)?;
    let mut files = match manifest {
        Some(_) => files_of_package(root, sources),
        None => Vec::new(),
    };
    // A manifest can also name a default file that is not there. When the file is there with
    // the other ending, the check of the folder says so.
    let is_default = MAIN_FILES.iter().any(|name| main == root.join(name));
    let has_main = MAIN_FILES
        .iter()
        .any(|name| is_there(&root.join(name), sources));
    let is_library = is_default && !has_main && !files.is_empty();
    if !is_library {
        checked.insert(canonical_machine_path(&main));
        let last = files.iter().all(|file| file == &main);
        checked.extend(check(root, last)?.into_values());
    }
    files.retain(|file| !checked.contains(&canonical_machine_path(file)));
    let mut files = imported_last(files, sources).into_iter();
    while let Some(file) = files.next() {
        if checked.insert(canonical_machine_path(&file)) {
            checked.extend(check(&file, files.len() == 0)?.into_values());
        }
    }
    Ok(())
}

/// The files under `src`, without those of another package in a folder there and without the
/// spec files.
fn files_of_package(root: &Path, sources: &Sources) -> Vec<PathBuf> {
    let src = root.join("src");
    let mut files = Vec::new();
    collect_sources(&src, &mut files);
    let canonical = canonical_machine_path_buf(&src);
    let new = sources.keys().filter(|file| !file.exists());
    files.extend(new.filter_map(|file| Some(src.join(file.strip_prefix(&canonical).ok()?))));
    files.sort();
    files.retain(|file| {
        let text = source_text(sources, &canonical_machine_path(file));
        if text.is_some_and(|text| is_spec_file(&text)) {
            return false;
        }
        let mut folders = file.ancestors().skip(1).take_while(|folder| *folder != src);
        !folders.any(|folder| ProjectFile::Manifest.find(folder).is_some())
    });
    files
}

/// The files that no other one imports come first. Their programs have most of the others,
/// which then need no check of their own.
fn imported_last(files: Vec<PathBuf>, sources: &Sources) -> Vec<PathBuf> {
    let mut imported = BTreeSet::new();
    let modules = files.into_iter().map(|file| {
        let source = source_text(sources, &canonical_machine_path(&file)).unwrap_or_default();
        let header = parser::declarations(&source);
        let module = header.and_then(|(module, imports)| {
            imported.extend(imports.into_iter().map(|import| import.path));
            module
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
