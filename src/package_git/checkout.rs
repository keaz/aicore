//! The checkout of the user, which `liyana` only reads.
//!
//! `liyana review` compares two versions of a project. It writes the files of both into folders
//! of its own. Nothing here changes the checkout, its index or the new files in it.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::repository::{cannot, git_in, run, EntryKind, Objects, Repository};

/// The checkout of a git repository.
pub(crate) struct Checkout {
    /// The folder with the files.
    root: PathBuf,
    repository: Repository,
}

/// The files of one version, by their path in the repository.
#[derive(Debug, Default)]
pub(crate) struct Files {
    /// The checksum of each file.
    pub(crate) checksums: BTreeMap<String, String>,
    /// Symbolic links. They can lead out of the version, so nothing follows them.
    pub(crate) links: Vec<String>,
    pub(crate) submodules: Vec<String>,
}

impl Files {
    /// One checksum for all files, with the names of the links and submodules.
    pub(crate) fn checksum(&self) -> String {
        let mut all = Sha256::new();
        for (path, checksum) in &self.checksums {
            all.update(format!("file {checksum} {path}\0"));
        }
        for path in &self.links {
            all.update(format!("link {path}\0"));
        }
        for path in &self.submodules {
            all.update(format!("submodule {path}\0"));
        }
        format!("sha256:{:x}", all.finalize())
    }
}

impl Checkout {
    /// The checkout that has the folder `folder`.
    pub(crate) fn of(folder: &Path) -> Result<Self, String> {
        let ask = |question: &str| {
            let output = run(git_in(folder).args(["rev-parse", question]))?;
            let path = String::from_utf8(output);
            let path = path.map_err(|_| "its path is no UTF-8".to_string())?;
            Ok::<_, String>(PathBuf::from(path.trim_end_matches(['\n', '\r'])))
        };
        Ok(Self {
            root: ask("--show-toplevel")?,
            repository: Repository::at(ask("--absolute-git-dir")?),
        })
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// The commit that `revision` names.
    pub(crate) fn commit(&self, revision: &str) -> Result<String, String> {
        self.repository
            .commit(revision)
            .map_err(|_| format!("git knows no commit `{revision}`"))
    }

    /// Writes the files of `commit` into the new folder `to`.
    pub(crate) fn write_commit(&self, commit: &str, to: &Path) -> Result<Files, String> {
        create(to)?;
        let mut objects = Objects::of(&self.repository)?;
        let mut files = Files::default();
        for entry in self.repository.entries(commit)? {
            match entry.kind {
                EntryKind::Submodule => files.submodules.push(entry.path),
                EntryKind::Link => files.links.push(entry.path),
                EntryKind::File => {
                    let file = to.join(&entry.path);
                    objects.write(&entry.object, &entry.path, &file)?;
                    let content = fs::read(&file).map_err(|error| cannot("read", &file, &error))?;
                    files.checksums.insert(entry.path, checksum_of(&content));
                }
            }
        }
        files.links.sort();
        files.submodules.sort();
        Ok(files)
    }

    /// The files in the checkout: those that git knows, and the new ones that it does not
    /// ignore. With `to`, it writes them into this new folder.
    pub(crate) fn files(&self, to: Option<&Path>) -> Result<Files, String> {
        let list = run(git_in(&self.root).args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ]))?;
        if let Some(to) = to {
            create(to)?;
        }
        let mut files = Files::default();
        let mut paths = Vec::new();
        for path in list.split(|byte| *byte == 0).filter(|it| !it.is_empty()) {
            let path = std::str::from_utf8(path)
                .map_err(|_| "it has a file whose name is no UTF-8".to_string())?;
            paths.push(path);
        }
        paths.sort_unstable();
        // A file with a conflict has several lines.
        paths.dedup();
        for path in paths {
            let file = self.root.join(path);
            let Ok(about) = fs::symlink_metadata(&file) else {
                // The user deleted it.
                continue;
            };
            if about.is_dir() {
                files
                    .submodules
                    .push(path.trim_end_matches('/').to_string());
            } else if about.is_symlink() {
                files.links.push(path.to_string());
            } else {
                let content = fs::read(&file).map_err(|error| cannot("read", &file, &error))?;
                files
                    .checksums
                    .insert(path.to_string(), checksum_of(&content));
                if let Some(to) = to {
                    let copy = to.join(path);
                    if let Some(folder) = copy.parent() {
                        create(folder)?;
                    }
                    fs::write(&copy, &content).map_err(|error| cannot("write", &copy, &error))?;
                }
            }
        }
        Ok(files)
    }
}

fn create(folder: &Path) -> Result<(), String> {
    fs::create_dir_all(folder).map_err(|error| cannot("create", folder, &error))
}

fn checksum_of(content: &[u8]) -> String {
    format!("{:x}", Sha256::digest(content))
}
