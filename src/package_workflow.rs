use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::diagnostics::{Diagnostic, DiagnosticError};
use crate::metrics::MetricsThresholds;
use crate::package_git::{Failure, GitSource, LockedGit, Request};
use crate::panic_setting::PanicSetting;
use crate::project_files::{is_of_tool, lock_file, ProjectFile, BUILD_FOLDER, CACHE_FOLDER};
use crate::project_root::{find_project_root, project_dir};
use crate::source_files::{self, is_source};
use crate::span::Span;

pub(crate) mod manifest;
mod walk;

use walk::{relative_path, without_dots, Commits, Purpose, Walk};

const LOCKFILE_SCHEMA_VERSION: u32 = 2;
/// Only a lockfile with a package from git has this version, so that an earlier `liyana` can read
/// the others.
const LOCKFILE_SCHEMA_VERSION_WITH_GIT: u32 = 3;

#[derive(Debug, Clone, Copy, Default)]
pub struct PackageOptions {
    pub offline: bool,
}

#[derive(Debug, Clone)]
pub struct DependencyContext {
    pub roots: Vec<PathBuf>,
    pub source_roots: Vec<PathBuf>,
    pub diagnostics: Vec<Diagnostic>,
    pub lockfile_used: bool,
    /// `diagnostics` says why a package is not in `roots`.
    pub is_incomplete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub package_name: String,
    pub version: Option<String>,
    /// `main = "src/start.liy"`. [`Manifest::main_file`] also has the file without this line.
    pub main: Option<String>,
    pub dependencies: Vec<ManifestDependency>,
    pub native: NativeLinkConfig,
    pub metrics: MetricsThresholds,
    /// `language = 1`
    pub language: Option<u32>,
    /// `unstable = ["std.concurrent.select_any"]`: what the package uses although it can
    /// change, each with its place in the file.
    pub unstable: Vec<(String, Span)>,
    /// `panic = "deny"` in `[checks]`, with the place of the value.
    pub panic: Option<(PanicSetting, Span)>,
    /// The keys and sections that `liyana` does not know, and a missing `language`.
    pub warnings: Vec<Diagnostic>,
}

impl Manifest {
    /// The file of the program, relative to the folder `root` of the package.
    pub fn main_file(&self, root: &Path, exists: impl Fn(&Path) -> bool) -> &str {
        let written = self.main.as_deref();
        written.unwrap_or_else(|| source_files::main_file(root, exists))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceManifest {
    pub members: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceBuildPlan {
    pub root: PathBuf,
    pub members: Vec<WorkspaceBuildMember>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceBuildMember {
    pub name: String,
    pub root: PathBuf,
    pub main: String,
    pub workspace_dependencies: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ManifestDependency {
    pub name: String,
    pub place: DependencyPlace,
    pub resolved_version: Option<String>,
    pub source_provenance: Option<String>,
    /// The place of the path or of the address in the manifest.
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum DependencyPlace {
    Folder(String),
    Git(GitSource),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NativeLinkConfig {
    pub libs: Vec<String>,
    pub search_paths: Vec<String>,
    pub objects: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Lockfile {
    pub schema_version: u32,
    pub package: String,
    pub dependencies: Vec<LockedDependency>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<WorkspaceLockMetadata>,
}

impl Lockfile {
    /// Versions before #808 wrote the full path of a package outside of `folder`, which has the
    /// lockfile. The order of the packages depends on the paths.
    fn with_paths_from(mut self, folder: &Path) -> Self {
        let shorten = |path: &mut String| {
            if Path::new(path).is_absolute() {
                // The path can be one of Windows such as `//?/C:/lib`, which needs its `\`.
                let full = if cfg!(windows) {
                    path.replace('/', "\\")
                } else {
                    path.clone()
                };
                *path = display_lock_path(folder, Path::new(&full));
            }
        };
        for dependency in &mut self.dependencies {
            if let LockedPlace::Path(path) = &mut dependency.place {
                shorten(path);
            }
        }
        if let Some(workspace) = &mut self.workspace {
            self.dependencies.sort_by_cached_key(|it| it.place.id());
            for member in &mut workspace.members {
                shorten(&mut member.path);
                member.dependency_paths.iter_mut().for_each(shorten);
                member.dependency_paths.sort();
            }
        } else {
            self.dependencies.sort();
        }
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct LockedDependency {
    pub name: String,
    #[serde(flatten)]
    pub place: LockedPlace,
    pub checksum: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_provenance: Option<String>,
}

/// `"path": "deps/util"` or `"git": { ... }` in `liyana.lock`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum LockedPlace {
    Path(String),
    Git(LockedGit),
}

impl LockedPlace {
    /// The text for this package in `dependency_paths` of a workspace.
    fn id(&self) -> String {
        match self {
            Self::Path(path) => path.clone(),
            Self::Git(git) => {
                let name = git.tag.as_ref().unwrap_or(&git.commit);
                format!("git {}#{name}/{}", git.url, git.dir)
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct WorkspaceLockMetadata {
    pub members: Vec<LockedWorkspaceMember>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct LockedWorkspaceMember {
    pub name: String,
    pub path: String,
    pub main: String,
    pub workspace_dependencies: Vec<String>,
    pub dependency_paths: Vec<String>,
}

#[derive(Debug, Clone)]
struct WorkspaceGraphNode {
    name: String,
    root: PathBuf,
    manifest: Manifest,
    workspace_dependencies: Vec<String>,
}

pub fn workspace_manifest_path(root: &Path) -> PathBuf {
    ProjectFile::Workspace.path_in(root)
}

pub fn read_workspace_manifest(workspace_root: &Path) -> anyhow::Result<Option<WorkspaceManifest>> {
    let workspace_root = canonical_or_self(workspace_root.to_path_buf());
    let path = workspace_manifest_path(&workspace_root);
    if !path.exists() {
        return Ok(None);
    }
    let as_text = |path: &Path| path.to_string_lossy().into_owned();
    let names = ProjectFile::Workspace.check_names(&workspace_root, as_text);
    names.map_err(DiagnosticError::from)?;
    let text = fs::read_to_string(&path)?;
    let shown = path.to_string_lossy();
    let manifest =
        manifest::parse_workspace_manifest(&text, &shown).map_err(DiagnosticError::from)?;
    Ok(Some(manifest))
}

pub fn workspace_build_plan(
    workspace_root: &Path,
) -> Result<Option<WorkspaceBuildPlan>, Diagnostic> {
    let workspace_root = canonical_or_self(workspace_root.to_path_buf());
    let Some(manifest) = read_workspace_manifest(&workspace_root).map_err(|err| {
        diagnostic_of(err, |err| {
            Diagnostic::error(
                "E2125",
                format!("failed to read workspace manifest: {err}"),
                &workspace_manifest_path(&workspace_root).to_string_lossy(),
                Span::new(0, 0),
            )
            .with_help(format!(
                "fix `{}` and run the command again",
                ProjectFile::Workspace.name_in(&workspace_root)
            ))
        })
    })?
    else {
        return Ok(None);
    };

    Ok(Some(build_workspace_plan(&workspace_root, &manifest)?))
}

fn build_workspace_plan(
    workspace_root: &Path,
    workspace_manifest: &WorkspaceManifest,
) -> Result<WorkspaceBuildPlan, Diagnostic> {
    if workspace_manifest.members.is_empty() {
        return Err(Diagnostic::error(
            "E2125",
            "workspace manifest must list at least one member",
            &workspace_manifest_path(workspace_root).to_string_lossy(),
            Span::new(0, 0),
        )
        .with_help("set `[workspace].members` to one or more package directories"));
    }

    let mut seen_member_paths = BTreeSet::new();
    let mut nodes = Vec::new();
    let mut name_to_root = BTreeMap::<String, PathBuf>::new();
    let mut root_to_name = BTreeMap::<PathBuf, String>::new();

    for member_path in &workspace_manifest.members {
        if !seen_member_paths.insert(member_path.clone()) {
            return Err(Diagnostic::error(
                "E2125",
                format!("workspace member path '{}' is duplicated", member_path),
                &workspace_manifest_path(workspace_root).to_string_lossy(),
                Span::new(0, 0),
            )
            .with_help("remove duplicate entries from `[workspace].members`"));
        }

        let member_root = canonical_or_self(workspace_root.join(member_path));
        let Some(member_manifest) = read_manifest(&member_root).map_err(|err| {
            diagnostic_of(err, |err| {
                Diagnostic::error(
                    "E2125",
                    format!(
                        "failed to read workspace member manifest '{}': {err}",
                        member_root.display()
                    ),
                    &workspace_manifest_path(workspace_root).to_string_lossy(),
                    Span::new(0, 0),
                )
                .with_help("each member of a workspace needs a valid `liyana.toml`")
            })
        })?
        else {
            return Err(Diagnostic::error(
                "E2125",
                format!(
                    "workspace member '{}' is missing liyana.toml",
                    member_root.display()
                ),
                &workspace_manifest_path(workspace_root).to_string_lossy(),
                Span::new(0, 0),
            )
            .with_help(
                "create `liyana.toml` for the member, or remove it from `[workspace].members`",
            ));
        };

        if let Some(existing) = name_to_root.get(&member_manifest.package_name) {
            return Err(Diagnostic::error(
                "E2125",
                format!(
                    "workspace package name '{}' is duplicated at '{}' and '{}'",
                    member_manifest.package_name,
                    existing.display(),
                    member_root.display()
                ),
                &workspace_manifest_path(workspace_root).to_string_lossy(),
                Span::new(0, 0),
            )
            .with_help("workspace package names must be globally unique"));
        }

        name_to_root.insert(member_manifest.package_name.clone(), member_root.clone());
        root_to_name.insert(member_root.clone(), member_manifest.package_name.clone());
        nodes.push(WorkspaceGraphNode {
            name: member_manifest.package_name.clone(),
            root: member_root,
            manifest: member_manifest,
            workspace_dependencies: Vec::new(),
        });
    }

    for node in &mut nodes {
        let mut deps = BTreeSet::new();
        for dep in &node.manifest.dependencies {
            let DependencyPlace::Folder(path) = &dep.place else {
                continue;
            };
            let dep_root = canonical_or_self(node.root.join(path));
            if let Some(target) = root_to_name.get(&dep_root) {
                if target != &node.name {
                    deps.insert(target.clone());
                }
                continue;
            }
            if let Some(target_root) = name_to_root.get(&dep.name) {
                let target_name = root_to_name
                    .get(target_root)
                    .cloned()
                    .unwrap_or_else(|| dep.name.clone());
                if target_name != node.name {
                    deps.insert(target_name);
                }
            }
        }
        node.workspace_dependencies = deps.into_iter().collect();
    }

    let mut indegree = BTreeMap::new();
    let mut dependents = BTreeMap::<String, BTreeSet<String>>::new();
    let mut member_deps = BTreeMap::<String, Vec<String>>::new();
    for node in &nodes {
        indegree.insert(node.name.clone(), 0usize);
        dependents.entry(node.name.clone()).or_default();
    }
    for node in &nodes {
        member_deps.insert(node.name.clone(), node.workspace_dependencies.clone());
        for dep in &node.workspace_dependencies {
            dependents
                .entry(dep.clone())
                .or_default()
                .insert(node.name.clone());
            *indegree.entry(node.name.clone()).or_default() += 1;
        }
    }

    let mut ready = indegree
        .iter()
        .filter_map(|(name, degree)| {
            if *degree == 0 {
                Some(name.clone())
            } else {
                None
            }
        })
        .collect::<BTreeSet<_>>();
    let mut build_order = Vec::new();

    while let Some(name) = ready.pop_first() {
        build_order.push(name.clone());
        let Some(children) = dependents.get(&name) else {
            continue;
        };
        for child in children {
            if let Some(entry) = indegree.get_mut(child) {
                if *entry > 0 {
                    *entry -= 1;
                }
                if *entry == 0 {
                    ready.insert(child.clone());
                }
            }
        }
    }

    if build_order.len() != nodes.len() {
        let cycle = find_workspace_cycle(&member_deps);
        let cycle_text = if cycle.is_empty() {
            "unable to derive package cycle path".to_string()
        } else {
            cycle.join(" -> ")
        };
        return Err(Diagnostic::error(
            "E2126",
            format!("workspace package cycle detected: {cycle_text}"),
            &workspace_manifest_path(workspace_root).to_string_lossy(),
            Span::new(0, 0),
        )
        .with_help("remove cyclic package dependencies by extracting shared packages"));
    }

    let node_by_name = nodes
        .into_iter()
        .map(|node| (node.name.clone(), node))
        .collect::<BTreeMap<_, _>>();

    let mut members = Vec::new();
    for name in build_order {
        if let Some(node) = node_by_name.get(&name) {
            members.push(WorkspaceBuildMember {
                name: node.name.clone(),
                root: node.root.clone(),
                main: node
                    .manifest
                    .main_file(&node.root, Path::exists)
                    .to_string(),
                workspace_dependencies: node.workspace_dependencies.clone(),
            });
        }
    }

    Ok(WorkspaceBuildPlan {
        root: workspace_root.to_path_buf(),
        members,
    })
}

fn find_workspace_cycle(member_deps: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    fn dfs(
        name: &str,
        member_deps: &BTreeMap<String, Vec<String>>,
        state: &mut BTreeMap<String, u8>,
        stack: &mut Vec<String>,
    ) -> Option<Vec<String>> {
        state.insert(name.to_string(), 1);
        stack.push(name.to_string());

        if let Some(deps) = member_deps.get(name) {
            for dep in deps {
                match state.get(dep).copied().unwrap_or(0) {
                    0 => {
                        if let Some(cycle) = dfs(dep, member_deps, state, stack) {
                            return Some(cycle);
                        }
                    }
                    1 => {
                        if let Some(start) = stack.iter().position(|entry| entry == dep) {
                            let mut cycle = stack[start..].to_vec();
                            cycle.push(dep.clone());
                            return Some(canonicalize_named_cycle(&cycle));
                        }
                    }
                    _ => {}
                }
            }
        }

        stack.pop();
        state.insert(name.to_string(), 2);
        None
    }

    let mut state = BTreeMap::<String, u8>::new();
    let mut stack = Vec::new();

    for name in member_deps.keys() {
        if state.get(name).copied().unwrap_or(0) == 0 {
            if let Some(cycle) = dfs(name, member_deps, &mut state, &mut stack) {
                return cycle;
            }
        }
    }

    Vec::new()
}

fn canonicalize_named_cycle(cycle: &[String]) -> Vec<String> {
    let mut nodes = cycle.to_vec();
    if nodes.len() > 1 && nodes.first() == nodes.last() {
        nodes.pop();
    }
    if nodes.is_empty() {
        return Vec::new();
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

    let mut canonical = best.unwrap_or(nodes);
    canonical.push(canonical[0].clone());
    canonical
}

pub(crate) fn find_workspace_root(path: &Path) -> Option<PathBuf> {
    let mut dir = if path.is_dir() {
        path.to_path_buf()
    } else {
        path.parent()?.to_path_buf()
    };
    loop {
        if workspace_manifest_path(&dir).exists() {
            return Some(canonical_or_self(dir));
        }
        let parent = dir.parent()?;
        dir = parent.to_path_buf();
    }
}

pub fn resolve_dependency_context(
    project_root: &Path,
    options: PackageOptions,
) -> anyhow::Result<DependencyContext> {
    resolve_with_checksums(project_root, options, &mut BTreeMap::new())
}

/// The digest of an unlocked path dependency is also the one needed for
/// the editor fingerprint of this request. Locked copies still get their
/// independent verification, including when resolving offline.
pub(crate) fn resolve_with_checksums(
    project_root: &Path,
    options: PackageOptions,
    checksums: &mut BTreeMap<PathBuf, PackageRevision>,
) -> anyhow::Result<DependencyContext> {
    checksums.clear();
    let written_root = project_root;
    let project_root = canonical_or_self(written_root.to_path_buf());
    let shown = |path: &Path| message_path(written_root, &project_root, path);
    let mut diagnostics = Vec::new();
    let mut roots = BTreeSet::new();
    let mut source_roots = BTreeSet::new();
    let without_packages = |diagnostics, is_incomplete| DependencyContext {
        roots: Vec::new(),
        source_roots: Vec::new(),
        diagnostics,
        lockfile_used: false,
        is_incomplete,
    };

    let Some(manifest) = read_manifest(written_root)? else {
        return Ok(without_packages(diagnostics, false));
    };
    diagnostics.extend(manifest.warnings.iter().cloned());

    let workspace_context = match workspace_context_for_project(&project_root) {
        Ok(context) => context,
        Err(diag) => {
            diagnostics.push(diag);
            return Ok(without_packages(diagnostics, false));
        }
    };

    let lock_root = workspace_context
        .as_ref()
        .map(|ctx| ctx.plan.root.clone())
        .unwrap_or_else(|| project_root.clone());
    let workspace_member_name = workspace_context
        .as_ref()
        .map(|ctx| ctx.member.name.clone());

    let lock_path = lockfile_path(&project_root);
    let lock = read_lockfile(&lock_root, shown)?;
    let mut commits = Commits::new(Purpose::Use, lock.as_ref(), options.offline);
    let expected = if options.offline && lock.is_some() {
        None
    } else if let Some(context) = workspace_context.as_ref().filter(|_| !options.offline) {
        match generate_workspace_lockfile_from_plan(&context.plan, &mut commits) {
            Ok(locked) => Some(locked),
            Err(diag) => {
                diagnostics.push(diag);
                return Ok(without_packages(diagnostics, false));
            }
        }
    } else {
        Some(generate_lockfile_from_manifest(
            &project_root,
            &project_root,
            &manifest,
            &mut commits,
        )?)
    };
    if lock.is_none() {
        *checksums = commits.checksums;
    }
    let problems = expected.iter().flat_map(|locked| &locked.problems);
    let of_project = problems.filter(|it| it.package == project_root);
    let mut problems: Vec<_> = of_project.map(|it| it.error.clone()).collect();
    for span in problems.iter_mut().flat_map(|error| &mut error.spans) {
        span.file = shown(Path::new(&span.file));
    }
    let mut is_incomplete = !problems.is_empty();
    // Without all packages, nobody knows what the lockfile has to be.
    let has_all_packages = expected.as_ref().is_none_or(|it| it.problems.is_empty());

    diagnostics.append(&mut problems);

    if let Some(lock) = &lock {
        if let Some(expected) = expected.as_ref().filter(|_| has_all_packages) {
            if *lock != expected.lock {
                diagnostics.push(
                    Diagnostic::error(
                        "E2106",
                        format!(
                            "lockfile drift detected between {} and {}",
                            ProjectFile::Manifest.name_in(&project_root),
                            ProjectFile::Lock.name_in(&lock_root)
                        ),
                        &shown(&lock_path),
                        Span::new(0, 0),
                    )
                    .with_help("run `liyana lock` to write the lockfile again from the manifest"),
                );
            }
        }

        let allowed = workspace_dependencies_of_member(lock, workspace_member_name.as_deref());
        if matches!(allowed, DependencySelection::MissingMemberMetadata) {
            diagnostics.push(
                Diagnostic::error(
                    "E2125",
                    "workspace lockfile is missing dependency metadata for the current package",
                    &shown(&lock_path),
                    Span::new(0, 0),
                )
                .with_help("run `liyana lock` from the workspace root to regenerate lock metadata"),
            );
        }

        for dep in lock.dependencies.iter().filter(|dep| allowed.has(dep)) {
            let path = match &dep.place {
                LockedPlace::Path(path) => path,
                LockedPlace::Git(git) => {
                    // `expected` has got the package and compared its checksum.
                    let found = if options.offline {
                        root_in_cache(dep, git)
                    } else {
                        git.root()
                    };
                    match found {
                        Ok(root) if root.is_dir() => {
                            source_roots.insert(root.clone());
                            roots.insert(root);
                        }
                        Ok(_) => is_incomplete = true,
                        Err(failure) => {
                            is_incomplete = true;
                            diagnostics.push(failure.at(&shown(&lock_path), Span::new(0, 0)));
                        }
                    }
                    continue;
                }
            };
            let source_root = resolve_locked_path(&lock_root, path);
            if source_root == project_root {
                continue;
            }

            source_roots.insert(source_root.clone());
            let mut cache_root = cache_path_for_dep(&lock_root, dep);
            if options.offline {
                if !cache_root.exists() {
                    // `--offline` cannot fill the cache, so it also reads the one of before.
                    let name = cache_root.file_name().unwrap_or_default();
                    let earlier = lock_root.join(".aic-cache").join(name);
                    if earlier.exists() {
                        cache_root = earlier;
                    }
                }
                if !cache_root.exists() {
                    diagnostics.push(
                        Diagnostic::error(
                            "E2108",
                            format!("offline cache entry missing for dependency '{}'", dep.name),
                            &shown(&lock_path),
                            Span::new(0, 0),
                        )
                        .with_help("run `liyana lock` online to populate the dependency cache"),
                    );
                    continue;
                }
                let cache_checksum = compute_package_checksum(&cache_root)?;
                if cache_checksum != dep.checksum {
                    diagnostics.push(
                        Diagnostic::error(
                            "E2109",
                            format!(
                                "offline cache checksum mismatch for dependency '{}': expected {}, found {}",
                                dep.name, dep.checksum, cache_checksum
                            ),
                            &shown(&cache_root),
                            Span::new(0, 0),
                        )
                        .with_help("run `liyana lock` online to refresh the corrupted cache entry"),
                    );
                    continue;
                }
                // `liyana lock` read this manifest with the `liyana` of that day.
                if let Err(err) = read_manifest(&cache_root) {
                    diagnostics.push(diagnostic_of(err, |err| {
                        Diagnostic::error(
                            "E2109",
                            format!("the cached dependency '{}' cannot be read: {err}", dep.name),
                            &shown(&cache_root),
                            Span::new(0, 0),
                        )
                    }));
                    continue;
                }
                roots.insert(cache_root);
            } else {
                if !source_root.exists() && !has_all_packages {
                    continue;
                }
                if !source_root.exists() {
                    diagnostics.push(
                        Diagnostic::error(
                            "E2107",
                            format!(
                                "dependency '{}' not found at '{}'",
                                dep.name,
                                shown(&source_root)
                            ),
                            &shown(&lock_path),
                            Span::new(0, 0),
                        )
                        .with_help("ensure dependency paths in the lockfile still exist, or run `liyana lock` to write it again"),
                    );
                    continue;
                }
                let current_checksum = compute_package_checksum(&source_root)?;
                if current_checksum != dep.checksum {
                    diagnostics.push(
                        Diagnostic::error(
                            "E2107",
                            format!(
                                "checksum mismatch for dependency '{}': expected {}, found {}",
                                dep.name, dep.checksum, current_checksum
                            ),
                            &shown(&source_root),
                            Span::new(0, 0),
                        )
                        .with_help("run `liyana lock` if this change is intentional"),
                    );
                    continue;
                }
                sync_cache_entry(&source_root, &cache_root)?;
                roots.insert(source_root);
            }
        }
    } else {
        if options.offline {
            diagnostics.push(
                Diagnostic::error(
                    "E2108",
                    format!(
                        "offline mode requires an existing {} lockfile",
                        name_of(&lock_path)
                    ),
                    &shown(&lock_root),
                    Span::new(0, 0),
                )
                .with_help("run `liyana lock` online first"),
            );
        }
        if let Some(LockedPackages { lock, .. }) = &expected {
            let allowed = workspace_dependencies_of_member(lock, workspace_member_name.as_deref());
            for dep in lock.dependencies.iter().filter(|dep| allowed.has(dep)) {
                // Without a lockfile there is no package from git.
                let LockedPlace::Path(path) = &dep.place else {
                    continue;
                };
                let root = resolve_locked_path(&lock_root, path);
                if root == project_root {
                    continue;
                }
                source_roots.insert(root.clone());
                roots.insert(root);
            }
        }
    }

    Ok(DependencyContext {
        roots: roots.into_iter().collect(),
        source_roots: source_roots.into_iter().collect(),
        diagnostics,
        lockfile_used: lock.is_some(),
        is_incomplete,
    })
}

/// The package `dep` of the lockfile, without the network.
fn root_in_cache(dep: &LockedDependency, git: &LockedGit) -> Result<PathBuf, Failure> {
    let source = git.source();
    let request = Request {
        name: &dep.name,
        source: &source,
        base: Path::new(""),
    };
    request.get(&git.commit, true)?;
    let root = git.root()?;
    let found = checksum_of_all_files(&root).unwrap_or_default();
    if found != dep.checksum {
        return Err(walk::wrong_checksum(&dep.name, git, &dep.checksum, &found));
    }
    Ok(root)
}

#[derive(Debug, Clone)]
struct WorkspaceContext {
    plan: WorkspaceBuildPlan,
    member: WorkspaceBuildMember,
}

fn workspace_context_for_project(
    project_root: &Path,
) -> Result<Option<WorkspaceContext>, Diagnostic> {
    let Some(workspace_root) = find_workspace_root(project_root) else {
        return Ok(None);
    };
    let Some(plan) = workspace_build_plan(&workspace_root)? else {
        return Ok(None);
    };
    let Some(member) = plan
        .members
        .iter()
        .find(|member| member.root == project_root)
        .cloned()
    else {
        return Err(Diagnostic::error(
            "E2125",
            format!(
                "package '{}' is not declared in workspace members",
                project_root.display()
            ),
            &workspace_manifest_path(&workspace_root).to_string_lossy(),
            Span::new(0, 0),
        )
        .with_help("add this package path to `[workspace].members`"));
    };
    Ok(Some(WorkspaceContext { plan, member }))
}

enum DependencySelection {
    All,
    Filter(BTreeSet<String>),
    MissingMemberMetadata,
}

impl DependencySelection {
    fn has(&self, dependency: &LockedDependency) -> bool {
        match self {
            Self::Filter(ids) => ids.contains(&dependency.place.id()),
            Self::All | Self::MissingMemberMetadata => true,
        }
    }
}

fn workspace_dependencies_of_member(
    lock: &Lockfile,
    member_name: Option<&str>,
) -> DependencySelection {
    let Some(member_name) = member_name else {
        return DependencySelection::All;
    };
    let Some(workspace) = lock.workspace.as_ref() else {
        return DependencySelection::All;
    };
    let Some(member) = workspace
        .members
        .iter()
        .find(|member| member.name == member_name)
    else {
        return DependencySelection::MissingMemberMetadata;
    };
    DependencySelection::Filter(member.dependency_paths.iter().cloned().collect())
}

pub fn generate_and_write_lockfile(project_root: &Path) -> anyhow::Result<PathBuf> {
    generate_and_write_lockfile_with(project_root, PackageOptions::default())
}

pub fn generate_and_write_lockfile_with(
    project_root: &Path,
    options: PackageOptions,
) -> anyhow::Result<PathBuf> {
    let project_root = canonical_or_self(project_root.to_path_buf());
    let lock_path = lockfile_path(&project_root);
    let folder = lock_path.parent().unwrap_or(Path::new(""));
    let names = ProjectFile::Lock.check_names(folder, |path| path.to_string_lossy().into_owned());
    names.map_err(DiagnosticError::from)?;
    let lock = generate_lockfile_with(&project_root, options)?;
    let json = serde_json::to_string_pretty(&lock)?;
    fs::write(&lock_path, format!("{json}\n"))?;
    let lock_root = lock_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| project_root.clone());

    for dep in &lock.dependencies {
        let LockedPlace::Path(path) = &dep.place else {
            continue;
        };
        let src = resolve_locked_path(&lock_root, path);
        if src.exists() {
            let cache = cache_path_for_dep(&lock_root, dep);
            sync_cache_entry(&src, &cache)?;
        }
    }

    Ok(lock_path)
}

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// The diagnostic in `err`, or the one that `otherwise` makes for another error.
pub(crate) fn diagnostic_of(
    err: anyhow::Error,
    otherwise: impl FnOnce(anyhow::Error) -> Diagnostic,
) -> Diagnostic {
    match err.downcast::<DiagnosticError>() {
        Ok(DiagnosticError(diagnostic)) => *diagnostic,
        Err(err) => otherwise(err),
    }
}

pub fn generate_lockfile(project_root: &Path) -> anyhow::Result<Lockfile> {
    generate_lockfile_with(project_root, PackageOptions::default())
}

fn generate_lockfile_with(
    project_root: &Path,
    options: PackageOptions,
) -> anyhow::Result<Lockfile> {
    let project_root = canonical_or_self(project_root.to_path_buf());
    // This command writes the file again, so it does not matter why an old one is unusable.
    let old = read_lockfile(&project_root, |path| path.to_string_lossy().into_owned());
    let old = old.unwrap_or_default();
    let mut commits = Commits::new(Purpose::Lock, old.as_ref(), options.offline);
    if let Some(workspace_root) = find_workspace_root(&project_root) {
        if let Some(plan) = workspace_build_plan(&workspace_root).map_err(DiagnosticError::from)? {
            if project_root == workspace_root
                || plan
                    .members
                    .iter()
                    .any(|member| member.root == project_root)
            {
                let locked = generate_workspace_lockfile_from_plan(&plan, &mut commits)
                    .map_err(DiagnosticError::from)?;
                return Ok(locked.complete()?);
            }
        }
    }

    let manifest = read_manifest(&project_root)?.ok_or_else(|| {
        let shown = project_root.to_string_lossy();
        let message = format!("there is no `liyana.toml` in `{shown}`");
        DiagnosticError::from(
            Diagnostic::error("E2131", message, &shown, Span::new(0, 0))
                .with_help("only a package has a lockfile; `liyana init` starts one"),
        )
    })?;
    let locked =
        generate_lockfile_from_manifest(&project_root, &project_root, &manifest, &mut commits)?;
    Ok(locked.complete()?)
}

/// The lockfile for the packages that are there.
struct LockedPackages {
    lock: Lockfile,
    problems: Vec<PackageProblem>,
}

/// A package that is not there, or that does not fit to the others.
struct PackageProblem {
    /// The project that needs it, itself or through its dependencies.
    package: PathBuf,
    error: Diagnostic,
}

impl LockedPackages {
    fn complete(self) -> Result<Lockfile, DiagnosticError> {
        match self.problems.into_iter().next() {
            Some(problem) => Err(problem.error.into()),
            None => Ok(self.lock),
        }
    }
}

pub fn read_manifest(project_root: &Path) -> anyhow::Result<Option<Manifest>> {
    let written_root = project_root;
    let project_root = canonical_or_self(written_root.to_path_buf());
    let Some(path) = ProjectFile::Manifest.find(&project_root) else {
        return Ok(None);
    };
    let shown = |path: &Path| message_path(written_root, &project_root, path);
    let names = ProjectFile::Manifest.check_names(&project_root, shown);
    names.map_err(DiagnosticError::from)?;
    let text = fs::read_to_string(&path)?;
    let shown = shown(&path);
    let manifest = manifest::parse_manifest(&text, &path, &shown).map_err(DiagnosticError::from)?;
    Ok(Some(manifest))
}

pub fn metrics_thresholds_for_input(input: &Path) -> anyhow::Result<MetricsThresholds> {
    let project_root = canonical_or_self(find_project_root(input));
    Ok(read_manifest(&project_root)?
        .map(|manifest| manifest.metrics)
        .unwrap_or_default())
}

pub fn native_link_config(project_root: &Path) -> anyhow::Result<NativeLinkConfig> {
    let Some(manifest) = read_manifest(project_root)? else {
        return Ok(NativeLinkConfig::default());
    };
    Ok(manifest.native)
}

/// The files that say which packages the program of a project has. They can be missing.
pub fn package_files(project_root: &Path) -> Vec<PathBuf> {
    // With each name, because a new file with the other one also changes the packages.
    let both = |kind: ProjectFile, folder: &Path| kind.names().map(|name| folder.join(name));
    let mut files = Vec::from(both(ProjectFile::Manifest, project_root));
    files.extend(both(ProjectFile::Lock, &effective_lock_root(project_root)));
    let workspace = find_workspace_root(project_root);
    files.extend(
        workspace
            .into_iter()
            .flat_map(|root| both(ProjectFile::Workspace, &root)),
    );
    files
}

pub fn lockfile_path(project_root: &Path) -> PathBuf {
    lock_file(&effective_lock_root(project_root))
}

fn effective_lock_root(project_root: &Path) -> PathBuf {
    let project_root = canonical_or_self(project_root.to_path_buf());
    let Some(workspace_root) = find_workspace_root(&project_root) else {
        return project_root;
    };

    match workspace_build_plan(&workspace_root) {
        Ok(Some(plan)) => {
            if project_root == workspace_root
                || plan
                    .members
                    .iter()
                    .any(|member| member.root == project_root)
            {
                workspace_root
            } else {
                project_root
            }
        }
        _ => workspace_root,
    }
}

/// Reads the lockfile of `project_root`; `shown` gives the path that error
/// messages print for it.
fn read_lockfile(
    project_root: &Path,
    shown: impl Fn(&Path) -> String,
) -> anyhow::Result<Option<Lockfile>> {
    let path = lockfile_path(project_root);
    if !path.exists() {
        return Ok(None);
    }
    let folder = path.parent().unwrap_or(Path::new(""));
    let names = ProjectFile::Lock.check_names(folder, &shown);
    names.map_err(DiagnosticError::from)?;
    let text = fs::read_to_string(&path)?;
    let unusable = |message: String| {
        let diagnostic = Diagnostic::error("E2106", message, &shown(&path), Span::new(0, 0));
        DiagnosticError::from(diagnostic.with_help("run `liyana lock` to write the file again"))
    };
    let mut lock = serde_json::from_str::<Lockfile>(&text)
        .map_err(|err| unusable(format!("the lockfile cannot be read: {err}")))?;
    match lock.schema_version {
        1 => {
            // Schema v1 did not include dependency traceability metadata.
            lock.schema_version = LOCKFILE_SCHEMA_VERSION;
        }
        LOCKFILE_SCHEMA_VERSION | LOCKFILE_SCHEMA_VERSION_WITH_GIT => {}
        _ => {
            return Err(unusable(format!(
                "the lockfile has the schema version {}, and this `liyana` reads up to {LOCKFILE_SCHEMA_VERSION_WITH_GIT}",
                lock.schema_version
            ))
            .into());
        }
    }
    for dependency in &lock.dependencies {
        if let LockedPlace::Git(git) = &dependency.place {
            git.check().map_err(|problem| {
                unusable(format!(
                    "the package `{}` in the lockfile: {problem}",
                    dependency.name
                ))
            })?;
        }
    }
    Ok(Some(lock.with_paths_from(folder)))
}

fn generate_workspace_lockfile_from_plan(
    plan: &WorkspaceBuildPlan,
    commits: &mut Commits,
) -> Result<LockedPackages, Diagnostic> {
    let mut dependency_map = BTreeMap::<String, LockedDependency>::new();
    let mut problems = Vec::new();
    let mut members = Vec::new();

    for member in &plan.members {
        let Some(member_manifest) = read_manifest(&member.root).map_err(|err| {
            diagnostic_of(err, |err| {
                Diagnostic::error(
                    "E2125",
                    format!(
                        "failed to read workspace member manifest '{}': {err}",
                        member.root.display()
                    ),
                    &workspace_manifest_path(&plan.root).to_string_lossy(),
                    Span::new(0, 0),
                )
                .with_help("each member of a workspace needs a valid `liyana.toml`")
            })
        })?
        else {
            return Err(Diagnostic::error(
                "E2125",
                format!(
                    "workspace member '{}' is missing liyana.toml",
                    member.root.display()
                ),
                &workspace_manifest_path(&plan.root).to_string_lossy(),
                Span::new(0, 0),
            )
            .with_help(
                "create `liyana.toml` for the member, or remove it from `[workspace].members`",
            ));
        };

        let member_packages =
            generate_lockfile_from_manifest(&plan.root, &member.root, &member_manifest, commits)
                .map_err(|err| {
                    diagnostic_of(err, |err| {
                        Diagnostic::error(
                            "E2125",
                            format!(
                        "failed to compute lockfile dependencies for workspace member '{}': {err}",
                        member.name
                    ),
                            &workspace_manifest_path(&plan.root).to_string_lossy(),
                            Span::new(0, 0),
                        )
                        .with_help("check package dependency paths and manifest syntax")
                    })
                })?;

        problems.extend(member_packages.problems);
        let member_lock = member_packages.lock;
        let mut dependency_paths = member_lock
            .dependencies
            .iter()
            .map(|dep| dep.place.id())
            .collect::<Vec<_>>();
        dependency_paths.sort();
        dependency_paths.dedup();

        for dep in member_lock.dependencies {
            dependency_map.entry(dep.place.id()).or_insert(dep);
        }

        let mut workspace_dependencies = member.workspace_dependencies.clone();
        workspace_dependencies.sort();
        workspace_dependencies.dedup();

        members.push(LockedWorkspaceMember {
            name: member.name.clone(),
            path: display_lock_path(&plan.root, &member.root),
            main: member.main.clone(),
            workspace_dependencies,
            dependency_paths,
        });
    }

    members.sort();

    let dependencies = dependency_map
        .into_values()
        .collect::<Vec<LockedDependency>>();

    let package = plan
        .root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("workspace")
        .to_string();

    let lock = Lockfile {
        schema_version: schema_version_for(&dependencies),
        package,
        dependencies,
        workspace: Some(WorkspaceLockMetadata { members }),
    };
    Ok(LockedPackages { lock, problems })
}

/// Finds the packages for the manifest in `package_root`. The lockfile is in `lock_root`.
fn generate_lockfile_from_manifest(
    lock_root: &Path,
    package_root: &Path,
    manifest: &Manifest,
    commits: &mut Commits,
) -> anyhow::Result<LockedPackages> {
    let mut walk = Walk::new(lock_root, commits);
    walk.start(package_root, manifest)?;

    let mut dependencies = walk.found;
    dependencies.sort();
    dependencies.dedup();
    let problems = walk.problems.into_iter().map(|error| PackageProblem {
        package: package_root.to_path_buf(),
        error,
    });
    Ok(LockedPackages {
        problems: problems.collect(),
        lock: Lockfile {
            schema_version: schema_version_for(&dependencies),
            package: manifest.package_name.clone(),
            dependencies,
            workspace: None,
        },
    })
}

fn schema_version_for(dependencies: &[LockedDependency]) -> u32 {
    let is_from_git = |dep: &LockedDependency| matches!(dep.place, LockedPlace::Git(_));
    if dependencies.iter().any(is_from_git) {
        LOCKFILE_SCHEMA_VERSION_WITH_GIT
    } else {
        LOCKFILE_SCHEMA_VERSION
    }
}

fn compute_package_checksum(root: &Path) -> anyhow::Result<String> {
    Ok(package_revision(root)?.checksum)
}

/// A package checksum identifies relative names and bytes. A link can
/// redirect diagnostics and name resolution without changing either.
pub(crate) struct PackageRevision {
    pub checksum: String,
    pub reusable: bool,
}

pub(crate) fn package_revision(root: &Path) -> anyhow::Result<PackageRevision> {
    checksum_of(root, is_in_checksum)
}

fn is_in_checksum(name: &str) -> bool {
    ProjectFile::Manifest.has_name(name) || is_source(Path::new(name))
}

/// The checksum that the package in `root` gets when some of its files change. `change` gives
/// the new path and the new text of a file, if it has them.
pub(crate) fn checksum_after_changes(
    root: &Path,
    change: impl Fn(&Path) -> (Option<PathBuf>, Option<String>),
) -> anyhow::Result<String> {
    let mut names = Vec::new();
    collect_checksum_files(root, root, &is_in_checksum, &mut names)?;
    let files = names.into_iter().map(|name| {
        let path = root.join(&name);
        let (new, text) = change(&path);
        let content = match text {
            Some(text) => text.into_bytes(),
            None => fs::read(&path)?,
        };
        let new = new.as_deref().and_then(Path::file_name);
        let name = new.map_or(name.clone(), |new| {
            let name = Path::new(&name).with_file_name(new);
            name.to_string_lossy().replace('\\', "/")
        });
        Ok((name, content))
    });
    let mut files = files.collect::<anyhow::Result<Vec<_>>>()?;
    files.sort();
    checksum_of_files(files.into_iter().map(Ok))
}

/// A package from git is always the same, so its checksum is over each file, for example over
/// a library that `[native]` names.
pub(crate) fn checksum_of_all_files(root: &Path) -> anyhow::Result<String> {
    // The file manager of macOS writes this one when somebody looks at the folder.
    Ok(checksum_of(root, |name| name != ".DS_Store")?.checksum)
}

fn checksum_of(root: &Path, is_part: impl Fn(&str) -> bool) -> anyhow::Result<PackageRevision> {
    let mut files = Vec::new();
    let reusable = collect_checksum_files(root, root, &is_part, &mut files)?;
    files.sort();
    let files = files.into_iter().map(|name| {
        let content = fs::read(root.join(&name))?;
        Ok((name, content))
    });
    Ok(PackageRevision {
        checksum: checksum_of_files(files)?,
        reusable,
    })
}

/// The names have `/` between their parts and are in order.
fn checksum_of_files(
    files: impl Iterator<Item = anyhow::Result<(String, Vec<u8>)>>,
) -> anyhow::Result<String> {
    let mut hasher = Sha256::new();
    for file in files {
        let (name, content) = file?;
        hasher.update(name.as_bytes());
        hasher.update([0]);
        hasher.update(content);
        hasher.update([0]);
    }

    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{:02x}", byte);
    }

    Ok(format!("sha256:{hex}"))
}

pub fn compute_package_checksum_for_path(root: &Path) -> anyhow::Result<String> {
    compute_package_checksum(root)
}

fn collect_checksum_files(
    root: &Path,
    dir: &Path,
    is_part: &impl Fn(&str) -> bool,
    out: &mut Vec<String>,
) -> anyhow::Result<bool> {
    if !dir.exists() {
        return Ok(false);
    }
    let mut reusable = true;
    let mut entries = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|e| e.path());
    for entry in entries {
        let path = entry.path();
        if !is_part_of_package(&path) {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();

        reusable &= entry.file_type().is_ok_and(|kind| !kind.is_symlink());
        if path.is_dir() {
            reusable &= collect_checksum_files(root, &path, is_part, out)?;
            continue;
        }

        if is_part(name) {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
        }
    }
    Ok(reusable)
}

/// The folder of a path in the lockfile of `lock_root`. It has no `..`, because others compare it
/// with the real path of a folder.
fn resolve_locked_path(lock_root: &Path, value: &str) -> PathBuf {
    without_dots(&lock_root.join(value))
}

/// The path of `package` in the lockfile of `lock_root`. Both are real folders. The lockfile
/// belongs to the project, so the path starts there, also for a package outside of it.
fn display_lock_path(lock_root: &Path, package: &Path) -> String {
    if package == lock_root {
        String::new()
    } else {
        relative_path(lock_root, package)
    }
}

fn cache_path_for_dep(project_root: &Path, dep: &LockedDependency) -> PathBuf {
    let short = dep
        .checksum
        .strip_prefix("sha256:")
        .unwrap_or(&dep.checksum)
        .chars()
        .take(16)
        .collect::<String>();
    project_root
        .join(CACHE_FOLDER)
        .join(format!("{}-{}", dep.name, short))
}

/// Makes `dst` a copy of `src`. Another `liyana` can use the cache of the same project
/// at this moment, so the entry changes only when it has to, and in one step.
fn sync_cache_entry(src: &Path, dst: &Path) -> anyhow::Result<()> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    if is_copy_of(src, dst).unwrap_or(false) {
        return Ok(());
    }
    let name = dst.file_name().unwrap_or_default().to_string_lossy();
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let scratch = dst.with_file_name(format!(".{name}.{}-{number}", std::process::id()));
    let result = copy_tree(src, &scratch.join("new"))
        .and_then(|()| replace_dir(&scratch, dst).map_err(anyhow::Error::from));
    let _ = fs::remove_dir_all(&scratch);
    result
}

/// Moves `scratch/new` to `dst`, and what was there into `scratch`.
pub(crate) fn replace_dir(scratch: &Path, dst: &Path) -> std::io::Result<()> {
    let new = scratch.join("new");
    let mut attempt = 0;
    loop {
        let Err(error) = fs::rename(&new, dst) else {
            return Ok(());
        };
        // `dst` can be gone by now, because another process does the same. So the kind
        // of the error counts too.
        let was_there = matches!(
            error.kind(),
            ErrorKind::DirectoryNotEmpty | ErrorKind::AlreadyExists
        );
        if !was_there && !dst.exists() {
            return Err(error);
        }
        if attempt == 8 {
            // Each time, another process was faster. Its copy is as new as this one.
            return Ok(());
        }
        let _ = fs::rename(dst, scratch.join(format!("old-{attempt}")));
        attempt += 1;
    }
}

/// Whether a file or folder in the folder of a package belongs to the package. The others
/// are of git, or `liyana` writes them. The checksum, a published package, an installed one
/// and the cache have to agree on this, so all of them ask here.
pub fn is_part_of_package(path: &Path) -> bool {
    let name = path.file_name().and_then(OsStr::to_str);
    name.is_none_or(is_name_in_package) && !is_build_output(path)
}

/// Whether the name begins with a point. A search for sources skips such files and folders,
/// because a tool or the system wrote them: macOS writes `._main.liy` next to `main.liy` on a
/// drive with exFAT and into a tar archive, and it has no text. A file that the user names is
/// used all the same, so only a search asks here.
pub fn is_hidden(path: &Path) -> bool {
    let name = path.file_name().map(OsStr::to_string_lossy);
    name.is_some_and(|name| name.starts_with('.'))
}

/// The same as [`is_part_of_package`] for the name of a file or folder that is not on the disk.
pub(crate) fn is_name_in_package(name: &str) -> bool {
    // See `is_hidden`. No package needs them, and they change without a change of the package.
    let is_hidden_source = name.starts_with('.') && is_source(Path::new(name));
    let is_of_macos = name.starts_with("._");
    let is_of_tool = matches!(name, ".git" | "target") || is_of_tool(name);
    !is_of_tool && !is_hidden_source && !is_of_macos
}

/// Adds the sources of the project in the folder `root`, without those that do not belong
/// to the package. A folder that does not exist has no files.
pub fn collect_project_sources(root: &Path, out: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    let read = |error: std::io::Error| {
        anyhow::Error::new(error).context(format!("failed to read {}", root.display()))
    };
    let entries = fs::read_dir(root).map_err(read)?;
    let mut entries = entries.collect::<Result<Vec<_>, _>>().map_err(read)?;
    entries.sort_by_key(|entry| entry.path());
    for entry in entries {
        let path = entry.path();
        let is_dir = path.is_dir();
        if !(is_dir || is_source(&path)) || is_hidden(&path) || !is_part_of_package(&path) {
            continue;
        }
        if is_dir {
            collect_project_sources(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

/// Whether `liyana build` wrote the file: it keeps a copy in the folder `.liyana` next to it,
/// or in `.aic` before it had this name.
fn is_build_output(path: &Path) -> bool {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    let folders = [BUILD_FOLDER, ".aic"].map(|folder| dir.join(folder).join("artifacts"));
    let mut kinds = folders
        .iter()
        .filter_map(|it| fs::read_dir(it).ok())
        .flatten()
        .peekable();
    if kinds.peek().is_none() {
        return false;
    }
    let Ok(content) = fs::read(path) else {
        return false;
    };
    let hash = format!("{:x}", Sha256::digest(content));
    let mut kinds = kinds.filter_map(Result::ok);
    kinds.any(|kind| kind.path().join(&hash).join(name).is_file())
}

/// Whether `copy_tree(src, dst)` would change nothing.
fn is_copy_of(src: &Path, dst: &Path) -> std::io::Result<bool> {
    let names = |dir: &Path| -> std::io::Result<BTreeSet<OsString>> {
        let mut names = BTreeSet::new();
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            if is_part_of_package(&entry.path()) {
                names.insert(entry.file_name());
            }
        }
        Ok(names)
    };
    let found = names(src)?;
    if found != names(dst)? {
        return Ok(false);
    }
    for name in found {
        let (from, to) = (src.join(&name), dst.join(&name));
        let is_same = match (from.is_dir(), to.is_dir()) {
            (true, true) => is_copy_of(&from, &to)?,
            (false, false) => fs::read(&from)? == fs::read(&to)?,
            _ => false,
        };
        if !is_same {
            return Ok(false);
        }
    }
    Ok(true)
}

fn copy_tree(src: &Path, dst: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(dst)?;
    let mut entries = fs::read_dir(src)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|e| e.path());
    for entry in entries {
        let src_path = entry.path();
        if !is_part_of_package(&src_path) {
            continue;
        }
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_tree(&src_path, &dst_path)?;
        } else {
            if let Some(parent) = dst_path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

/// The path a message prints for `path`, a file or directory of the project.
///
/// Messages print real paths, with one exception: when `written_root` is empty,
/// the working directory is the project root and the entry path was written from
/// it (`liyana check src/main.liy`), so files of the project are printed relative
/// to it as well (`liyana.lock`).
fn message_path(written_root: &Path, project_root: &Path, path: &Path) -> String {
    let relative = if written_root.as_os_str().is_empty() {
        path.strip_prefix(project_root).ok()
    } else {
        None
    };
    relative
        .map(project_dir)
        .unwrap_or(path)
        .to_string_lossy()
        .to_string()
}

fn canonical_or_self(path: PathBuf) -> PathBuf {
    fs::canonicalize(project_dir(&path)).unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::{
        checksum_of_all_files, compute_package_checksum, generate_and_write_lockfile,
        generate_lockfile, is_copy_of, is_part_of_package, lockfile_path,
        metrics_thresholds_for_input, native_link_config, read_lockfile, read_manifest,
        read_workspace_manifest, resolve_dependency_context, sync_cache_entry,
        workspace_build_plan, DependencyPlace, PackageOptions, LOCKFILE_SCHEMA_VERSION,
    };

    fn write_workspace_demo(root: &std::path::Path) {
        fs::create_dir_all(root.join("packages/util/src")).expect("mkdir util");
        fs::create_dir_all(root.join("packages/app/src")).expect("mkdir app");
        fs::create_dir_all(root.join("packages/tool/src")).expect("mkdir tool");

        fs::write(
            root.join("liyana.workspace.toml"),
            "[workspace]\nmembers = [\"packages/app\", \"packages/tool\", \"packages/util\"]\n",
        )
        .expect("write workspace manifest");

        fs::write(
            root.join("packages/util/liyana.toml"),
            "[package]\nname = \"util_pkg\"\nmain = \"src/main.liy\"\n",
        )
        .expect("write util manifest");
        fs::write(
            root.join("packages/util/src/main.liy"),
            "module util_pkg.main;\nfn value() -> Int { 41 }\n",
        )
        .expect("write util source");

        fs::write(
            root.join("packages/tool/liyana.toml"),
            "[package]\nname = \"tool_pkg\"\nmain = \"src/main.liy\"\n",
        )
        .expect("write tool manifest");
        fs::write(
            root.join("packages/tool/src/main.liy"),
            "module tool_pkg.main;\nfn ping() -> Int { 1 }\n",
        )
        .expect("write tool source");

        fs::write(
            root.join("packages/app/liyana.toml"),
            concat!(
                "[package]\n",
                "name = \"app_pkg\"\n",
                "main = \"src/main.liy\"\n\n",
                "[dependencies]\n",
                "util_pkg = { path = \"../util\" }\n",
            ),
        )
        .expect("write app manifest");
        fs::write(
            root.join("packages/app/src/main.liy"),
            "module app_pkg.main;\nimport util_pkg.main;\nfn main() -> Int { value() }\n",
        )
        .expect("write app source");
    }

    #[test]
    fn parses_manifest_dependencies() {
        let dir = tempdir().expect("tempdir");
        fs::write(
            dir.path().join("liyana.toml"),
            r#"[package]
name = "app"
main = "src/main.liy"

[dependencies]
util = { path = "deps/util" }
net = "deps/net"
http = { path = "deps/http", resolved_version = "1.2.3", source_provenance = "registry_root=/tmp/registry;index=/tmp/registry/index/http.json" }
"#,
        )
        .expect("write manifest");

        let manifest = read_manifest(dir.path())
            .expect("manifest")
            .expect("manifest present");
        assert_eq!(manifest.package_name, "app");
        assert_eq!(manifest.main.as_deref(), Some("src/main.liy"));
        assert_eq!(manifest.dependencies.len(), 3);
        let http_dep = manifest
            .dependencies
            .iter()
            .find(|dep| dep.name == "http")
            .expect("http dependency");
        assert_eq!(
            http_dep.place,
            DependencyPlace::Folder("deps/http".to_string())
        );
        assert_eq!(http_dep.resolved_version.as_deref(), Some("1.2.3"));
        assert_eq!(
            http_dep.source_provenance.as_deref(),
            Some("registry_root=/tmp/registry;index=/tmp/registry/index/http.json")
        );
    }

    #[test]
    fn parses_native_link_configuration() {
        let dir = tempdir().expect("tempdir");
        fs::write(
            dir.path().join("liyana.toml"),
            r#"[package]
name = "ffi_app"
main = "src/main.liy"

[native]
libs = ["m", "z"]
search_paths = ["native/lib"]
objects = ["native/libextra.a"]
"#,
        )
        .expect("write manifest");
        let native = native_link_config(dir.path()).expect("native config");
        assert_eq!(native.libs, vec!["m".to_string(), "z".to_string()]);
        assert_eq!(native.search_paths, vec!["native/lib".to_string()]);
        assert_eq!(native.objects, vec!["native/libextra.a".to_string()]);
    }

    #[test]
    fn parses_metrics_threshold_configuration() {
        let dir = tempdir().expect("tempdir");
        fs::write(
            dir.path().join("liyana.toml"),
            r#"[package]
name = "metrics_app"
main = "src/main.liy"

[metrics]
max_cyclomatic = 9
max_cognitive = 14
max_lines = 30
max_params = 3
max_nesting_depth = 2
"#,
        )
        .expect("write manifest");
        let manifest = read_manifest(dir.path())
            .expect("manifest")
            .expect("manifest present");
        assert_eq!(manifest.metrics.max_cyclomatic, Some(9));
        assert_eq!(manifest.metrics.max_cognitive, Some(14));
        assert_eq!(manifest.metrics.max_lines, Some(30));
        assert_eq!(manifest.metrics.max_params, Some(3));
        assert_eq!(manifest.metrics.max_nesting_depth, Some(2));
    }

    #[test]
    fn resolves_metrics_thresholds_from_nearest_manifest() {
        let dir = tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("src")).expect("mkdir src");
        fs::write(
            dir.path().join("liyana.toml"),
            r#"[package]
name = "metrics_app"
main = "src/main.liy"

[metrics]
max_cyclomatic = 11
"#,
        )
        .expect("write manifest");
        fs::write(
            dir.path().join("src/main.liy"),
            "fn main() -> Int { if true { 1 } else { 0 } }\n",
        )
        .expect("write source");

        let thresholds = metrics_thresholds_for_input(&dir.path().join("src/main.liy"))
            .expect("metrics thresholds");
        assert_eq!(thresholds.max_cyclomatic, Some(11));
    }

    #[test]
    fn parses_workspace_manifest_members() {
        let dir = tempdir().expect("tempdir");
        fs::write(
            dir.path().join("liyana.workspace.toml"),
            "[workspace]\nmembers = [\"packages/app\", \"packages/util\"]\n",
        )
        .expect("write workspace manifest");
        let manifest = read_workspace_manifest(dir.path())
            .expect("workspace manifest")
            .expect("workspace manifest present");
        assert_eq!(
            manifest.members,
            vec!["packages/app".to_string(), "packages/util".to_string()]
        );
    }

    #[test]
    fn workspace_build_plan_is_deterministic_and_topological() {
        let dir = tempdir().expect("tempdir");
        write_workspace_demo(dir.path());

        let plan_a = workspace_build_plan(dir.path())
            .expect("workspace plan")
            .expect("workspace present");
        let plan_b = workspace_build_plan(dir.path())
            .expect("workspace plan")
            .expect("workspace present");
        assert_eq!(plan_a, plan_b);
        let names = plan_a
            .members
            .iter()
            .map(|member| member.name.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec![
                "tool_pkg".to_string(),
                "util_pkg".to_string(),
                "app_pkg".to_string()
            ]
        );
    }

    #[test]
    fn workspace_cycle_detection_is_actionable() {
        let dir = tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("packages/a/src")).expect("mkdir a");
        fs::create_dir_all(dir.path().join("packages/b/src")).expect("mkdir b");
        fs::write(
            dir.path().join("liyana.workspace.toml"),
            "[workspace]\nmembers = [\"packages/a\", \"packages/b\"]\n",
        )
        .expect("write workspace manifest");

        fs::write(
            dir.path().join("packages/a/liyana.toml"),
            concat!(
                "[package]\nname = \"a_pkg\"\nmain = \"src/main.liy\"\n\n",
                "[dependencies]\nb_pkg = { path = \"../b\" }\n",
            ),
        )
        .expect("write a manifest");
        fs::write(
            dir.path().join("packages/a/src/main.liy"),
            "module a_pkg.main;\nfn main() -> Int { 0 }\n",
        )
        .expect("write a source");

        fs::write(
            dir.path().join("packages/b/liyana.toml"),
            concat!(
                "[package]\nname = \"b_pkg\"\nmain = \"src/main.liy\"\n\n",
                "[dependencies]\na_pkg = { path = \"../a\" }\n",
            ),
        )
        .expect("write b manifest");
        fs::write(
            dir.path().join("packages/b/src/main.liy"),
            "module b_pkg.main;\nfn main() -> Int { 0 }\n",
        )
        .expect("write b source");

        let diag = workspace_build_plan(dir.path()).expect_err("workspace cycle");
        assert_eq!(diag.code, "E2126");
        assert!(diag.message.contains("a_pkg -> b_pkg -> a_pkg"));
    }

    #[test]
    fn workspace_lockfile_is_shared_and_deterministic() {
        let dir = tempdir().expect("tempdir");
        write_workspace_demo(dir.path());

        let lock_a = generate_lockfile(dir.path()).expect("lock a");
        let lock_b = generate_lockfile(dir.path()).expect("lock b");
        assert_eq!(lock_a, lock_b);
        assert!(lock_a.workspace.is_some());

        let lock_path = generate_and_write_lockfile(&dir.path().join("packages/app"))
            .expect("write workspace lock");
        let lock_path_canonical = fs::canonicalize(&lock_path).expect("canonical lock path");
        let expected_canonical =
            fs::canonicalize(dir.path().join("liyana.lock")).expect("canonical expected lock path");
        assert_eq!(lock_path_canonical, expected_canonical);
        assert!(!dir.path().join("packages/app/liyana.lock").exists());
    }

    #[test]
    fn workspace_member_context_uses_shared_lockfile_dependencies() {
        let dir = tempdir().expect("tempdir");
        write_workspace_demo(dir.path());
        generate_and_write_lockfile(dir.path()).expect("write workspace lock");

        let app_root = dir.path().join("packages/app");
        let context = resolve_dependency_context(&app_root, PackageOptions::default())
            .expect("resolve workspace app");
        assert!(
            context.diagnostics.is_empty(),
            "diags={:#?}",
            context.diagnostics
        );

        let util_root = dir.path().join("packages/util");
        let tool_root = dir.path().join("packages/tool");
        let canonical_sources = context
            .source_roots
            .iter()
            .map(|root| fs::canonicalize(root).unwrap_or_else(|_| root.clone()))
            .collect::<Vec<_>>();
        let util_canonical = fs::canonicalize(&util_root).expect("canonical util");
        let tool_canonical = fs::canonicalize(&tool_root).expect("canonical tool");
        assert!(canonical_sources.contains(&util_canonical));
        assert!(!canonical_sources.contains(&tool_canonical));
        let lock_canonical = fs::canonicalize(lockfile_path(&app_root)).expect("canonical lock");
        let expected_lock =
            fs::canonicalize(dir.path().join("liyana.lock")).expect("expected lock");
        assert_eq!(lock_canonical, expected_lock);
    }

    #[test]
    fn lockfile_generation_is_deterministic() {
        let dir = tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("src")).expect("mkdir src");
        fs::create_dir_all(dir.path().join("deps/util/src")).expect("mkdir dep");

        fs::write(
            dir.path().join("liyana.toml"),
            "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n\n[dependencies]\nutil = { path = \"deps/util\", resolved_version = \"1.0.0\", source_provenance = \"registry_root=/tmp/registry;index=/tmp/registry/index/util.json\" }\n",
        )
        .expect("write app manifest");
        fs::write(dir.path().join("src/main.liy"), "fn main() -> Int { 0 }\n").expect("write app");

        fs::write(
            dir.path().join("deps/util/liyana.toml"),
            "[package]\nname = \"util\"\nmain = \"src/main.liy\"\n",
        )
        .expect("write dep manifest");
        fs::write(
            dir.path().join("deps/util/src/main.liy"),
            "module util.main;\nfn answer() -> Int { 42 }\n",
        )
        .expect("write dep source");

        let lock1 = generate_lockfile(dir.path()).expect("lockfile");
        let lock2 = generate_lockfile(dir.path()).expect("lockfile");
        assert_eq!(lock1, lock2);
        assert_eq!(lock1.schema_version, LOCKFILE_SCHEMA_VERSION);
        let util = lock1
            .dependencies
            .iter()
            .find(|dep| dep.name == "util")
            .expect("util dependency");
        assert_eq!(util.resolved_version.as_deref(), Some("1.0.0"));
        assert_eq!(
            util.source_provenance.as_deref(),
            Some("registry_root=/tmp/registry;index=/tmp/registry/index/util.json")
        );
    }

    #[test]
    fn read_lockfile_migrates_schema_version_one() {
        let dir = tempdir().expect("tempdir");
        fs::write(
            dir.path().join("liyana.lock"),
            r#"{
  "schema_version": 1,
  "package": "app",
  "dependencies": [
    {
      "name": "util",
      "path": "deps/util",
      "checksum": "sha256:1234"
    }
  ]
}
"#,
        )
        .expect("write lockfile");

        let lock = read_lockfile(dir.path(), |path| path.display().to_string())
            .expect("read lockfile")
            .expect("lockfile present");
        assert_eq!(lock.schema_version, LOCKFILE_SCHEMA_VERSION);
        assert_eq!(lock.dependencies.len(), 1);
        assert_eq!(lock.dependencies[0].resolved_version, None);
        assert_eq!(lock.dependencies[0].source_provenance, None);
    }

    /// The loader and the daemon compare these folders with the real path of a file.
    #[test]
    fn a_locked_package_outside_the_project_has_its_real_folder() {
        let dir = tempdir().expect("tempdir");
        let [app, lib] = ["app", "lib"].map(|name| dir.path().join(name));
        let dependency = "\n[dependencies]\nlib = { path = \"../lib\" }\n";
        for (folder, name, rest) in [(&app, "app", dependency), (&lib, "lib", "")] {
            fs::create_dir(folder).expect("make a folder");
            let manifest = format!("[package]\nname = \"{name}\"\n{rest}");
            fs::write(folder.join("liyana.toml"), manifest).expect("write a manifest");
        }
        let lib = vec![fs::canonicalize(lib).expect("find the package")];
        generate_and_write_lockfile(&app).expect("write the lockfile");
        let context =
            resolve_dependency_context(&app, PackageOptions::default()).expect("find the packages");
        assert!(context.lockfile_used && context.diagnostics.is_empty());
        assert_eq!((&context.roots, &context.source_roots), (&lib, &lib));
    }

    #[test]
    fn detects_lockfile_checksum_drift() {
        let dir = tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("src")).expect("mkdir src");
        fs::create_dir_all(dir.path().join("deps/util/src")).expect("mkdir dep");

        fs::write(
            dir.path().join("liyana.toml"),
            "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n\n[dependencies]\nutil = { path = \"deps/util\" }\n",
        )
        .expect("write app manifest");
        fs::write(dir.path().join("src/main.liy"), "fn main() -> Int { 0 }\n").expect("write app");

        fs::write(
            dir.path().join("deps/util/liyana.toml"),
            "[package]\nname = \"util\"\nmain = \"src/main.liy\"\n",
        )
        .expect("write dep manifest");
        fs::write(
            dir.path().join("deps/util/src/main.liy"),
            "module util.main;\nfn answer() -> Int { 42 }\n",
        )
        .expect("write dep source");

        generate_and_write_lockfile(dir.path()).expect("write lockfile");

        fs::write(
            dir.path().join("deps/util/src/main.liy"),
            "module util.main;\nfn answer() -> Int { 7 }\n",
        )
        .expect("tamper dep source");

        let context = resolve_dependency_context(dir.path(), PackageOptions::default())
            .expect("resolve context");
        assert!(context.diagnostics.iter().any(|d| d.code == "E2107"));
    }

    #[test]
    fn offline_mode_uses_cache() {
        let dir = tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("src")).expect("mkdir src");
        fs::create_dir_all(dir.path().join("deps/util/src")).expect("mkdir dep");

        fs::write(
            dir.path().join("liyana.toml"),
            "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n\n[dependencies]\nutil = { path = \"deps/util\" }\n",
        )
        .expect("write app manifest");
        fs::write(dir.path().join("src/main.liy"), "fn main() -> Int { 0 }\n").expect("write app");

        fs::write(
            dir.path().join("deps/util/liyana.toml"),
            "[package]\nname = \"util\"\nmain = \"src/main.liy\"\n",
        )
        .expect("write dep manifest");
        fs::write(
            dir.path().join("deps/util/src/main.liy"),
            "module util.main;\nfn answer() -> Int { 42 }\n",
        )
        .expect("write dep source");

        generate_and_write_lockfile(dir.path()).expect("write lockfile");

        fs::remove_dir_all(dir.path().join("deps/util")).expect("remove source dependency");

        let context = resolve_dependency_context(dir.path(), PackageOptions { offline: true })
            .expect("resolve context");
        assert!(
            context.diagnostics.is_empty(),
            "diags={:#?}",
            context.diagnostics
        );
        assert!(!context.roots.is_empty());
    }

    #[test]
    fn several_commands_can_write_one_cache_entry() {
        let dir = tempdir().expect("tempdir");
        let sources = ["a", "b"].map(|name| {
            let source = dir.path().join(name);
            fs::create_dir_all(source.join("src")).expect("mkdir source");
            for file in ["liyana.toml", "src/main.liy", "src/more.liy"] {
                fs::write(source.join(file), format!("{name} {file}")).expect("write source");
            }
            source
        });
        let entry = dir.path().join(".aic-cache/util-1");
        std::thread::scope(|scope| {
            for number in 0..4 {
                let (sources, entry) = (&sources, &entry);
                scope.spawn(move || {
                    for turn in 0..50 {
                        let source = &sources[(number + turn) % 2];
                        sync_cache_entry(source, entry).expect("write the entry");
                    }
                });
            }
        });
        let is_whole = |source| is_copy_of(source, &entry).expect("read the entry");
        assert!(sources.iter().any(|source| is_whole(source)));
        let left = fs::read_dir(dir.path().join(".aic-cache")).expect("read cache");
        assert_eq!(left.count(), 1);
    }

    #[test]
    fn online_mode_recovers_corrupted_cache() {
        let dir = tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("src")).expect("mkdir src");
        fs::create_dir_all(dir.path().join("deps/util/src")).expect("mkdir dep");

        fs::write(
            dir.path().join("liyana.toml"),
            "[package]\nname = \"app\"\nmain = \"src/main.liy\"\n\n[dependencies]\nutil = { path = \"deps/util\" }\n",
        )
        .expect("write app manifest");
        fs::write(dir.path().join("src/main.liy"), "fn main() -> Int { 0 }\n").expect("write app");

        fs::write(
            dir.path().join("deps/util/liyana.toml"),
            "[package]\nname = \"util\"\nmain = \"src/main.liy\"\n",
        )
        .expect("write dep manifest");
        fs::write(
            dir.path().join("deps/util/src/main.liy"),
            "module util.main;\nfn answer() -> Int { 42 }\n",
        )
        .expect("write dep source");

        generate_and_write_lockfile(dir.path()).expect("write lockfile");

        let cache_root = dir.path().join(crate::project_files::CACHE_FOLDER);
        let mut entries = fs::read_dir(&cache_root)
            .expect("read cache")
            .collect::<Result<Vec<_>, _>>()
            .expect("cache entries");
        entries.sort_by_key(|e| e.path());
        let first_cache = entries.first().expect("cache entry").path();
        fs::write(
            first_cache.join("src/main.liy"),
            "module util.main;\nfn answer() -> Int { 0 }\n",
        )
        .expect("corrupt cache source");

        let offline_context =
            resolve_dependency_context(dir.path(), PackageOptions { offline: true })
                .expect("offline context");
        assert!(offline_context
            .diagnostics
            .iter()
            .any(|d| d.code == "E2109"));

        let online_context = resolve_dependency_context(dir.path(), PackageOptions::default())
            .expect("online context");
        assert!(
            online_context.diagnostics.iter().all(|d| d.code != "E2109"),
            "online context should refresh cache"
        );

        let offline_context =
            resolve_dependency_context(dir.path(), PackageOptions { offline: true })
                .expect("offline context");
        assert!(
            offline_context.diagnostics.is_empty(),
            "offline context should pass after refresh: {:#?}",
            offline_context.diagnostics
        );
    }

    #[test]
    fn checksum_changes_when_source_changes() {
        let dir = tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("src")).expect("mkdir src");
        fs::write(dir.path().join("src/main.liy"), "fn main() -> Int { 0 }\n")
            .expect("write source");
        let a = compute_package_checksum(dir.path()).expect("checksum a");
        fs::write(dir.path().join("src/main.liy"), "fn main() -> Int { 1 }\n")
            .expect("write source");
        let b = compute_package_checksum(dir.path()).expect("checksum b");
        assert_ne!(a, b);
    }

    #[test]
    fn files_of_macos_and_hidden_sources_belong_to_no_package() {
        let dir = tempdir().expect("tempdir");
        let write = |name: &str| fs::write(dir.path().join(name), name).expect("write file");
        write("main.liy");
        write("README.md");
        let checksums = || {
            let sources = compute_package_checksum(dir.path()).expect("checksum");
            (
                sources,
                checksum_of_all_files(dir.path()).expect("checksum"),
            )
        };
        let before = checksums();
        for name in ["._main.liy", "._README.md", "._aic.toml", ".draft.liy"] {
            write(name);
            assert!(!is_part_of_package(&dir.path().join(name)), "{name}");
        }
        assert_eq!(checksums(), before);
        // Another file with a point can be a part of a package from git.
        write(".editorconfig");
        let after = checksums();
        assert_eq!(after.0, before.0);
        assert_ne!(after.1, before.1);
    }
}
