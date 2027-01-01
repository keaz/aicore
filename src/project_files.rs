//! The names of the files and folders that `liyana` has in a project.
//!
//! The names from before the language was called Liyana, such as `aic.toml`, work until version
//! 1.0: see `docs/compatibility-migration-policy.md`. Each command asks here, so all of them
//! find the same project and the same lock file.

use std::fs;
use std::path::{Path, PathBuf};

use crate::diagnostics::Diagnostic;
use crate::span::Span;

/// A file with a fixed name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectFile {
    /// `liyana.toml`
    Manifest,
    /// `liyana.workspace.toml`
    Workspace,
    /// `liyana.lock`
    Lock,
    /// `liyana.registry.json`
    Registry,
}

impl ProjectFile {
    pub const ALL: [Self; 4] = [Self::Manifest, Self::Workspace, Self::Lock, Self::Registry];

    /// The present name and the one from before.
    pub const fn names(self) -> [&'static str; 2] {
        match self {
            Self::Manifest => ["liyana.toml", "aic.toml"],
            Self::Workspace => ["liyana.workspace.toml", "aic.workspace.toml"],
            Self::Lock => ["liyana.lock", "aic.lock"],
            Self::Registry => ["liyana.registry.json", "aic.registry.json"],
        }
    }

    /// The kind of the file with this name, without its folder.
    pub fn of(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.has_name(name))
    }

    pub fn has_name(self, name: &str) -> bool {
        self.names().contains(&name)
    }

    /// The file in `folder`. With both names it is the present one, and the command that reads
    /// it reports [`ProjectFile::check_names`].
    pub fn find(self, folder: &Path) -> Option<PathBuf> {
        let files = self.names().map(|name| folder.join(name));
        files.into_iter().find(|file| file.exists())
    }

    /// The path of the file in `folder`, with the present name when it is not there.
    pub fn path_in(self, folder: &Path) -> PathBuf {
        let found = self.find(folder);
        found.unwrap_or_else(|| folder.join(self.names()[0]))
    }

    /// The name of [`ProjectFile::path_in`], for a message.
    pub fn name_in(self, folder: &Path) -> &'static str {
        let mut names = self.names().into_iter();
        let found = names.find(|name| folder.join(name).exists());
        found.unwrap_or(self.names()[0])
    }

    /// The error E2138 when `folder` has the file with both names, because nothing says which
    /// one is right. `shown` gives the path for the message.
    pub fn check_names(
        self,
        folder: &Path,
        shown: impl Fn(&Path) -> String,
    ) -> Result<(), Diagnostic> {
        let [present, old] = self.names();
        let real = |name: &str| fs::canonicalize(folder.join(name)).ok();
        // A link can give one file both names.
        let is_one = match (real(present), real(old)) {
            (Some(present), Some(old)) => present == old,
            _ => true,
        };
        if is_one {
            return Ok(());
        }
        Err(Diagnostic::error(
            "E2138",
            format!("`{present}` and `{old}` are in one folder, and only one of them can count"),
            &shown(&folder.join(old)),
            Span::new(0, 0),
        )
        .with_help(format!(
            "delete the one that is out of date; `{present}` is the present name of this file"
        )))
    }
}

/// The lock file of the project or the workspace in `folder`. A new one gets the name that fits
/// to the other files, so an earlier version still finds it next to an `aic.toml`.
pub fn lock_file(folder: &Path) -> PathBuf {
    if let Some(found) = ProjectFile::Lock.find(folder) {
        return found;
    }
    let owner = [ProjectFile::Workspace, ProjectFile::Manifest]
        .into_iter()
        .find(|kind| kind.find(folder).is_some());
    let is_old = owner.is_some_and(|kind| kind.name_in(folder) == kind.names()[1]);
    folder.join(ProjectFile::Lock.names()[usize::from(is_old)])
}

/// Files that `liyana` can make again. Nothing reads the ones of an earlier version.
pub const CACHE_FOLDER: &str = ".liyana-cache";
/// The same next to a program that `liyana build` writes.
pub const BUILD_FOLDER: &str = ".liyana";

/// Folders with files that belong to the user, the present name first.
pub const CHECKPOINTS: [&str; 2] = [".liyana-checkpoints", ".aic-checkpoints"];
pub const SESSIONS: [&str; 2] = [".liyana-sessions", ".aic-sessions"];

/// One of these folders in the project `root`. It keeps its old name as long as no folder has
/// the present one.
pub fn folder_of_user(root: &Path, [present, old]: [&str; 2]) -> PathBuf {
    let present = root.join(present);
    let old = root.join(old);
    if !present.exists() && old.is_dir() {
        old
    } else {
        present
    }
}

/// The endings of the names in a project that begin with `.liyana`, or with `.aic` from before.
const FOLDER_ENDINGS: [&str; 6] = [
    "",
    "-cache",
    "-checkpoints",
    "-migration",
    "-replay",
    "-sessions",
];

/// Whether a file or folder with this name belongs to `liyana`, and is no part of a package.
pub fn is_of_tool(name: &str) -> bool {
    let ending = [".liyana", ".aic"]
        .into_iter()
        .find_map(|start| name.strip_prefix(start));
    ending.is_some_and(|ending| FOLDER_ENDINGS.contains(&ending))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::{tempdir, TempDir};

    fn folder_with(files: &[&str]) -> TempDir {
        let folder = tempdir().expect("tempdir");
        for file in files {
            fs::write(folder.path().join(file), *file).expect("write a file");
        }
        folder
    }

    fn shown(path: &Path) -> String {
        let name = path.file_name().expect("a name");
        name.to_string_lossy().into_owned()
    }

    #[test]
    fn each_file_is_found_with_each_of_its_names() {
        for kind in ProjectFile::ALL {
            let [present, old] = kind.names();
            for name in [present, old] {
                let folder = folder_with(&[name]);
                assert_eq!(kind.find(folder.path()), Some(folder.path().join(name)));
                assert_eq!(kind.name_in(folder.path()), name);
                assert_eq!(kind.check_names(folder.path(), shown).ok(), Some(()));
                assert_eq!(ProjectFile::of(name), Some(kind));
            }
            let none = folder_with(&[]);
            assert_eq!(kind.find(none.path()), None);
            assert_eq!(kind.path_in(none.path()), none.path().join(present));

            let both = folder_with(&[present, old]);
            assert_eq!(kind.find(both.path()), Some(both.path().join(present)));
            let error = kind.check_names(both.path(), shown).expect_err("an error");
            assert_eq!((error.code.as_str(), &*error.spans[0].file), ("E2138", old));
            assert!(error.message.contains(present), "{}", error.message);
        }
        assert_eq!(ProjectFile::of("cargo.toml"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_can_give_a_file_both_names() {
        let folder = folder_with(&["liyana.toml"]);
        let link = folder.path().join("aic.toml");
        std::os::unix::fs::symlink("liyana.toml", link).expect("link");
        let names = ProjectFile::Manifest.check_names(folder.path(), shown);
        assert!(names.is_ok(), "{names:?}");
    }

    #[test]
    fn a_new_lock_file_has_the_name_that_fits_to_the_project() {
        for (files, expected) in [
            (&["liyana.toml"][..], "liyana.lock"),
            (&["aic.toml"], "aic.lock"),
            (&["aic.workspace.toml", "liyana.toml"], "aic.lock"),
            (&["liyana.workspace.toml", "aic.toml"], "liyana.lock"),
            (&["liyana.toml", "aic.lock"], "aic.lock"),
            (&[], "liyana.lock"),
        ] {
            let folder = folder_with(files);
            assert_eq!(shown(&lock_file(folder.path())), expected, "{files:?}");
        }
    }

    #[test]
    fn a_folder_of_the_user_keeps_its_old_name() {
        let folder = tempdir().expect("tempdir");
        let name = || shown(&folder_of_user(folder.path(), SESSIONS));
        assert_eq!(name(), ".liyana-sessions");
        fs::create_dir(folder.path().join(".aic-sessions")).expect("make folder");
        assert_eq!(name(), ".aic-sessions");
        fs::create_dir(folder.path().join(".liyana-sessions")).expect("make folder");
        assert_eq!(name(), ".liyana-sessions");
    }

    #[test]
    fn a_package_has_no_folder_of_the_tool() {
        for name in [
            ".liyana",
            ".aic",
            ".aic-cache",
            ".liyana-cache",
            ".aic-replay",
            ".liyana-sessions",
            ".aic-checkpoints",
        ] {
            assert!(is_of_tool(name), "{name}");
        }
        for name in ["liyana", ".liyana-notes", "aic.toml", ".aicx", ".git"] {
            assert!(!is_of_tool(name), "{name}");
        }
    }
}
