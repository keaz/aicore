//! Finds the packages of a program: its dependencies, and those of the dependencies.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use super::{
    canonical_or_self, compute_package_checksum, display_lock_path, read_manifest, DependencyPlace,
    LockedDependency, LockedPlace, Lockfile, Manifest, ManifestDependency,
};
use crate::diagnostics::Diagnostic;
use crate::package_git::address::{folder_inside, kind_of, Kind};
use crate::package_git::{Failure, GitSource, LockedGit, Request, Wanted};
use crate::project_files::ProjectFile;
use crate::span::Span;

/// Where the walk gets the commits of the packages from git.
pub(super) struct Commits<'a> {
    lock: Option<&'a Lockfile>,
    purpose: Purpose,
    is_offline: bool,
    /// Members of a workspace can reach the same path dependency. Read its
    /// bytes once per resolution, never across requests or for git packages.
    pub(super) checksums: BTreeMap<PathBuf, super::PackageRevision>,
    /// The tags of each repository that answered.
    tags: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    /// `liyana lock`: the repositories say where their tags are. `liyana.lock` is the old one.
    Lock,
    /// Each other command: only the lockfile counts.
    Use,
}

impl<'a> Commits<'a> {
    pub(super) fn new(purpose: Purpose, lock: Option<&'a Lockfile>, is_offline: bool) -> Self {
        Self {
            lock,
            purpose,
            is_offline,
            tags: BTreeMap::new(),
            checksums: BTreeMap::new(),
        }
    }

    fn locked(&self) -> impl Iterator<Item = (&'a LockedDependency, &'a LockedGit)> {
        let dependencies = self.lock.into_iter().flat_map(|lock| &lock.dependencies);
        dependencies.filter_map(|dependency| match &dependency.place {
            LockedPlace::Git(git) => Some((dependency, git)),
            LockedPlace::Path(_) => None,
        })
    }

    /// The commit for a package, whose files are in the cache then.
    fn get(&mut self, request: &Request) -> Result<String, Failure> {
        let Request { name, source, .. } = request;
        let mut locked = self.locked().filter(|(_, git)| git.source() == **source);
        let locked = locked.next().map(|(_, git)| git.commit.clone());
        let commit = match (self.purpose, &source.wanted, locked) {
            (Purpose::Lock, Wanted::Commit(commit), _) => commit.clone(),
            (Purpose::Lock, Wanted::Tag(tag), locked) if !self.is_offline => {
                let found = request.commit_of(tag, &mut self.tags)?;
                match locked {
                    Some(locked) if locked != found => {
                        return Err(request.moved(tag, &locked, &found))
                    }
                    _ => found,
                }
            }
            (_, _, Some(locked)) => locked,
            (Purpose::Lock, _, None) => {
                return Err(Failure::new(
                    "E2108",
                    format!(
                        "the package `{name}` is not in the lockfile, and `--offline` cannot ask `{}` for {}",
                        source.url,
                        source.wanted.shown()
                    ),
                    "run `liyana lock` without `--offline` once",
                ))
            }
            (Purpose::Use, _, None) => {
                return Err(Failure::new(
                    "E2106",
                    format!(
                        "the package `{name}`, {} of `{}`, is not in the lockfile",
                        source.wanted.shown(),
                        source.url
                    ),
                    "run `liyana lock`: only the commit in the lockfile says which files a package from git has",
                ))
            }
        };
        request.get(&commit, self.is_offline)?;
        Ok(commit)
    }

    /// The files of a commit are always the same, so another checksum is a wrong lockfile.
    fn check_checksum(&self, name: &str, git: &LockedGit, found: &str) -> Result<(), Failure> {
        let mut locked = self.locked();
        match locked.find(|(_, other)| *other == git) {
            Some((locked, _)) if self.purpose == Purpose::Use && locked.checksum != found => {
                Err(wrong_checksum(name, git, &locked.checksum, found))
            }
            _ => Ok(()),
        }
    }
}

pub(super) fn wrong_checksum(name: &str, git: &LockedGit, locked: &str, found: &str) -> Failure {
    Failure::new(
        "E2107",
        format!(
            "checksum mismatch for dependency '{name}': expected {locked}, found {found} for the commit `{}`",
            git.commit
        ),
        "the lockfile was changed by hand or by a merge; run `liyana lock` to write it again",
    )
}

pub(super) struct Walk<'a, 'lock> {
    /// The folder of the lockfile.
    lock_root: &'a Path,
    commits: &'a mut Commits<'lock>,
    project: PathBuf,
    visited: BTreeSet<PathBuf>,
    named: BTreeMap<String, Version>,
    pub(super) found: Vec<LockedDependency>,
    pub(super) problems: Vec<Diagnostic>,
}

/// A package whose dependencies the walk reads.
struct Package<'a> {
    root: &'a Path,
    git: Option<&'a LockedGit>,
    /// The packages from the project to this one.
    way: &'a [String],
    /// The dependency of the project on this way.
    begin: Option<Span>,
}

/// The one version of a package in the program.
struct Version {
    root: PathBuf,
    checksum: String,
    /// Which one it is, and why the program has it.
    about: String,
}

impl<'a, 'lock> Walk<'a, 'lock> {
    pub(super) fn new(lock_root: &'a Path, commits: &'a mut Commits<'lock>) -> Self {
        Self {
            lock_root,
            commits,
            project: PathBuf::new(),
            visited: BTreeSet::new(),
            named: BTreeMap::new(),
            found: Vec::new(),
            problems: Vec::new(),
        }
    }

    pub(super) fn start(&mut self, root: &Path, manifest: &Manifest) -> anyhow::Result<()> {
        self.project = root.to_path_buf();
        let name = &manifest.package_name;
        let version = Version {
            root: root.to_path_buf(),
            checksum: String::new(),
            about: format!("`{name}` is the project itself"),
        };
        self.named.insert(name.clone(), version);
        let package = Package {
            root,
            git: None,
            way: std::slice::from_ref(name),
            begin: None,
        };
        self.add(&package, manifest.dependencies.clone())
    }

    fn add(
        &mut self,
        package: &Package,
        mut dependencies: Vec<ManifestDependency>,
    ) -> anyhow::Result<()> {
        dependencies.sort();
        for dependency in dependencies {
            let (root, git) = match self.place_of(package, &dependency) {
                Ok(place) => place,
                Err(failure) => {
                    let mut error = failure.at(&manifest_of(package.root), dependency.span);
                    if package.way.len() > 1 {
                        let way = shown_way(package.way, &dependency.name);
                        error = error.with_help(format!("the program needs it through {way}"));
                    }
                    self.problems.push(error);
                    continue;
                }
            };
            self.add_package(package, dependency, root, git)?;
        }
        Ok(())
    }

    fn add_package(
        &mut self,
        parent: &Package,
        dependency: ManifestDependency,
        root: PathBuf,
        git: Option<LockedGit>,
    ) -> anyhow::Result<()> {
        // Two packages can name one commit in two ways. The lockfile needs both, because the
        // next command looks for what a manifest says.
        let is_new = !self.visited.contains(&root);
        if !is_new && git.is_none() {
            return Ok(());
        }
        let (name, version, children) = match read_manifest(&root)? {
            Some(manifest) => (
                manifest.package_name,
                manifest.version,
                manifest.dependencies,
            ),
            None => (dependency.name.clone(), None, Vec::new()),
        };
        let checksum = match &git {
            Some(_) => super::checksum_of_all_files(&root)?,
            None if self.commits.purpose == Purpose::Use => {
                match self.commits.checksums.entry(root.clone()) {
                    std::collections::btree_map::Entry::Occupied(found) => {
                        found.get().checksum.clone()
                    }
                    std::collections::btree_map::Entry::Vacant(slot) => slot
                        .insert(super::package_revision(&root)?)
                        .checksum
                        .clone(),
                }
            }
            None => compute_package_checksum(&root)?,
        };
        let place = match git.clone() {
            Some(git) => LockedPlace::Git(git),
            None => LockedPlace::Path(display_lock_path(self.lock_root, &root)),
        };
        let begin = parent.begin.unwrap_or(dependency.span);
        if let Some(git) = &git {
            if let Err(failure) = self.commits.check_checksum(&name, git, &checksum) {
                let error = failure.at(&manifest_of(parent.root), dependency.span);
                self.problems.push(error);
                return Ok(());
            }
        }

        let way = [parent.way, std::slice::from_ref(&name)].concat();
        let this = Version {
            root: root.clone(),
            checksum: checksum.clone(),
            about: format!(
                "{} has {}",
                shown_way(parent.way, &name),
                shown_version(&place, version.or(dependency.resolved_version.clone()))
            ),
        };
        match self.named.get(&name) {
            Some(other) if other.root != root => {
                let error = self.two_versions(&name, other, &this, begin);
                self.problems.push(error);
                return Ok(());
            }
            Some(_) => {}
            None => {
                self.named.insert(name.clone(), this);
            }
        }

        self.found.push(LockedDependency {
            name,
            place,
            checksum,
            resolved_version: dependency.resolved_version,
            source_provenance: dependency.source_provenance,
        });
        if !is_new {
            return Ok(());
        }
        self.visited.insert(root.clone());
        let package = Package {
            root: &root,
            git: git.as_ref(),
            way: &way,
            begin: Some(begin),
        };
        self.add(&package, children)
    }

    /// The folder of a dependency, which is there.
    fn place_of(
        &mut self,
        package: &Package,
        dependency: &ManifestDependency,
    ) -> Result<(PathBuf, Option<LockedGit>), Failure> {
        let name = &dependency.name;
        match (&dependency.place, package.git) {
            (DependencyPlace::Folder(path), None) => {
                let root = canonical_or_self(package.root.join(path));
                if !root.is_dir() {
                    return Err(missing_folder(package.root, dependency, path));
                }
                Ok((root, None))
            }
            (DependencyPlace::Folder(path), Some(git)) => {
                let Some(dir) = folder_inside(&git.dir, path) else {
                    return Err(Failure::new(
                        "E2134",
                        format!("the folder `{path}` of the dependency `{name}` is not in the repository `{}`", git.url),
                        "a package from git can use folders of its repository, and packages of other repositories with `git`",
                    ));
                };
                let git = LockedGit { dir, ..git.clone() };
                let root = git.root()?;
                if !root.is_dir() {
                    return Err(missing_folder(package.root, dependency, path));
                }
                Ok((root, Some(git)))
            }
            (DependencyPlace::Git(source), parent) => {
                let source = &self.from_lock_root(package.root, parent, name, source)?;
                let request = Request {
                    name,
                    source,
                    base: self.lock_root,
                };
                let commit = self.commits.get(&request)?;
                let git = LockedGit::new(source, commit, String::new());
                let root = git.root()?;
                if ProjectFile::Manifest.find(&root).is_none() {
                    return Err(Failure::new(
                        "E2134",
                        format!("the repository `{}` of the package `{name}` has no `liyana.toml` in its root", source.url),
                        "only a package can be a dependency, and it has to be the whole repository",
                    ));
                }
                Ok((root, Some(git)))
            }
        }
    }

    /// The lockfile names a folder from its own place, as the manifest does. So the project works
    /// in another folder and on another computer.
    fn from_lock_root(
        &self,
        root: &Path,
        parent: Option<&LockedGit>,
        name: &str,
        source: &GitSource,
    ) -> Result<GitSource, Failure> {
        let mut source = source.clone();
        let path = Path::new(&source.url);
        if kind_of(&source.url) != Ok(Kind::Folder) || path.is_absolute() {
            return Ok(source);
        }
        if parent.is_some() {
            return Err(Failure::new(
                "E2134",
                format!("the package `{name}` is in the folder `{}`, and nobody knows from where: the package that needs it comes from git", source.url),
                "a package from git needs a full address for the packages that it uses",
            ));
        }
        source.url = relative_path(self.lock_root, &root.join(path));
        Ok(source)
    }

    fn two_versions(&self, name: &str, one: &Version, other: &Version, at: Span) -> Diagnostic {
        let what = if one.checksum == other.checksum {
            "copies"
        } else {
            "versions"
        };
        Diagnostic::error(
            "E2132",
            format!("the program has two {what} of the package `{name}`"),
            &manifest_of(&self.project),
            at,
        )
        .with_help(one.about.clone())
        .with_help(other.about.clone())
        .with_help(format!(
            "a program can have one version of a package: choose versions of its dependencies that need the same `{name}`, or, if these are two different packages, give one of them another `name` in its `[package]`"
        ))
    }
}

fn manifest_of(root: &Path) -> String {
    let manifest = ProjectFile::Manifest.path_in(root);
    manifest.to_string_lossy().into_owned()
}

/// `app -> http -> json`
fn shown_way(way: &[String], last: &str) -> String {
    format!("`{} -> {last}`", way.join(" -> "))
}

fn shown_version(place: &LockedPlace, version: Option<String>) -> String {
    let version = version.map_or(String::new(), |version| format!("version {version}, "));
    match place {
        LockedPlace::Path(path) => format!("{version}the folder `{path}`"),
        LockedPlace::Git(git) => {
            let tag = git.tag.iter().map(|tag| format!("the tag `{tag}`, "));
            format!(
                "{version}{}the commit `{}` of `{}`",
                tag.collect::<String>(),
                git.commit,
                git.url
            )
        }
    }
}

/// The error for a dependency of the package in `package_root` that has no folder.
fn missing_folder(package_root: &Path, dependency: &ManifestDependency, path: &str) -> Failure {
    let name = &dependency.name;
    let message = if package_root.join(path).exists() {
        format!("the dependency `{name}` has to be a folder, and `{path}` is a file")
    } else {
        format!("the folder `{path}` of the dependency `{name}` does not exist")
    };
    let help = match &dependency.resolved_version {
        Some(version) => {
            format!("`liyana pkg install {name}@{version}` gets it from the registry again")
        }
        None => "correct the path, or put the package into this folder".to_string(),
    };
    Failure::new("E2107", message, help)
}

/// The full path `path` without `.` and `..`. The root has no folder above it.
pub(super) fn without_dots(path: &Path) -> PathBuf {
    let mut parts: Vec<Component> = Vec::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                parts.pop_if(|last| matches!(last, Component::Normal(_)));
            }
            part => parts.push(part),
        }
    }
    parts.into_iter().collect()
}

/// The way from the folder `from` to `to`, with `/`. Both are full paths, and `from` is a real
/// one. There is no way to another drive of Windows, so the full path stays.
pub(super) fn relative_path(from: &Path, to: &Path) -> String {
    let to = without_dots(to);
    let parts = to.components().collect::<Vec<_>>();
    let from = from.components().collect::<Vec<_>>();
    let same = from.iter().zip(&parts).take_while(|(a, b)| a == b).count();
    if same == 0 {
        return to.to_string_lossy().replace('\\', "/");
    }
    let up = from[same..].iter().map(|_| "..".to_string());
    let down = parts[same..].iter();
    let down = down.map(|part| part.as_os_str().to_string_lossy().into_owned());
    let path = up.chain(down).collect::<Vec<_>>().join("/");
    if path.is_empty() {
        ".".to_string()
    } else {
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_goes_from_one_folder_to_another() {
        for (from, to, path) in [
            ("/a/b", "/a/b/../c", "../c"),
            ("/a/b", "/a/b/c/./d", "c/d"),
            ("/a/b", "/x", "../../x"),
            ("/a/b", "/a/b", "."),
            ("/a/b", "/../x", "../../x"),
        ] {
            assert_eq!(relative_path(Path::new(from), Path::new(to)), path);
        }
    }
}
