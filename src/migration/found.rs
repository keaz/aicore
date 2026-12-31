//! Looks through the folder of a migration.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Context;

use super::{is_ir_candidate_json, names};
use crate::package_workflow::{is_hidden, is_part_of_package, read_manifest, DependencyPlace};
use crate::project_files::ProjectFile;
use crate::source_files::is_source;

/// Hidden folders of a project whose files can name a source, for example `.github/workflows`.
const SETTINGS_FOLDERS: [&str; 5] = [
    ".circleci",
    ".devcontainer",
    ".github",
    ".gitlab",
    ".vscode",
];

/// The files of a project, each list in the order of the paths.
#[derive(Debug, Default)]
pub(super) struct Found {
    /// Sources and files with the IR.
    pub candidates: Vec<PathBuf>,
    pub project_files: Vec<PathBuf>,
    /// Snapshots of `liyana test --mode golden`. Their names contain the ones of the sources.
    pub snapshots: Vec<PathBuf>,
    pub ignore_files: Vec<PathBuf>,
    /// The folders for checkpoints and sessions, with their old names.
    pub folders_of_user: Vec<PathBuf>,
    /// The other files, which can name one of the files above.
    pub others: Vec<PathBuf>,
    /// The parts that have old names and belong to somebody else, with the reason.
    pub left_alone: Vec<(PathBuf, &'static str)>,
}

/// `root` has no links in its path.
pub(super) fn look_through(root: &Path) -> anyhow::Result<Found> {
    let mut found = Found::default();
    found.add_folder(root, root)?;
    found.leave_installed_packages();
    Ok(found)
}

impl Found {
    fn add_folder(&mut self, root: &Path, folder: &Path) -> anyhow::Result<()> {
        for path in entries(folder)? {
            let name = path.file_name().unwrap_or_default();
            let name = name.to_string_lossy().into_owned();
            if path.is_dir() {
                self.add_part(root, path, &name)?;
                continue;
            }
            if name == ".gitignore" {
                self.ignore_files.push(path);
                continue;
            }
            if !is_part_of_package(&path) {
                continue;
            }
            let is_candidate =
                !is_hidden(&path) && (is_source(&path) || is_ir_candidate_json(&path));
            let files = if ProjectFile::of(&name).is_some() {
                &mut self.project_files
            } else if is_candidate {
                &mut self.candidates
            } else if names::source_of_snapshot(&path).is_some() {
                &mut self.snapshots
            } else {
                &mut self.others
            };
            files.push(path);
        }
        Ok(())
    }

    /// A folder with this `name` in a folder of the project.
    fn add_part(&mut self, root: &Path, path: PathBuf, name: &str) -> anyhow::Result<()> {
        if SETTINGS_FOLDERS.contains(&name) {
            return self.add_others(&path);
        }
        if names::is_former_folder_of_user(name) {
            self.folders_of_user.push(path);
            return Ok(());
        }
        if !is_folder_of_project(&path) {
            return Ok(());
        }
        if path.is_symlink() {
            let target = fs::canonicalize(&path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            // The search finds a folder of the project at its own place.
            if !target.starts_with(root) {
                self.leave(path, "a link to a folder outside of the project");
            }
            return Ok(());
        }
        if path.join(".git").exists() {
            self.leave(path, "a repository of its own");
            return Ok(());
        }
        self.add_folder(root, &path)
    }

    fn add_others(&mut self, folder: &Path) -> anyhow::Result<()> {
        for path in entries(folder)? {
            if path.is_symlink() {
                continue;
            }
            if path.is_dir() {
                self.add_others(&path)?;
            } else {
                self.others.push(path);
            }
        }
        Ok(())
    }

    fn leave(&mut self, folder: PathBuf, reason: &'static str) {
        if has_former_names(&folder) {
            self.left_alone.push((folder, reason));
        }
    }

    /// `liyana pkg install` writes the packages of a registry into the project.
    fn leave_installed_packages(&mut self) {
        let mut installed = Vec::new();
        for file in &self.project_files {
            let folder = file.parent().unwrap_or(Path::new(""));
            let Ok(Some(manifest)) = read_manifest(folder) else {
                continue;
            };
            for dependency in manifest.dependencies {
                let is_installed = dependency.source_provenance.is_some();
                if let (true, DependencyPlace::Folder(path)) = (is_installed, dependency.place) {
                    installed.extend(fs::canonicalize(folder.join(path)));
                }
            }
        }
        installed.sort();
        installed.dedup();
        for folder in installed {
            let mut has_any = false;
            for files in [
                &mut self.candidates,
                &mut self.project_files,
                &mut self.snapshots,
                &mut self.ignore_files,
                &mut self.folders_of_user,
                &mut self.others,
            ] {
                let count = files.len();
                files.retain(|file| !file.starts_with(&folder));
                has_any |= files.len() < count;
            }
            if has_any {
                self.leave(folder, "a package from a registry");
            }
        }
        self.left_alone.sort();
    }
}

/// Whether the search looks into this folder.
fn is_folder_of_project(path: &Path) -> bool {
    !is_hidden(path) && !path.ends_with("node_modules") && is_part_of_package(path)
}

/// Whether a migration of `folder` has something to do. It follows no links.
fn has_former_names(folder: &Path) -> bool {
    let entries = entries(folder).unwrap_or_default();
    entries.iter().any(|path| {
        if path.is_symlink() {
            false
        } else if path.is_dir() {
            is_folder_of_project(path) && has_former_names(path)
        } else {
            names::present_name(path).is_some() && is_part_of_package(path)
        }
    })
}

fn entries(folder: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let read = || -> std::io::Result<Vec<_>> {
        let entries = fs::read_dir(folder)?;
        entries.map(|entry| Ok(entry?.path())).collect()
    };
    let mut entries = read().with_context(|| format!("failed to read {}", folder.display()))?;
    entries.sort();
    Ok(entries)
}
