//! Indexes belong to one request and one dependency resolution. Nothing here
//! contains resolved names, type information, ownership or proof results.

use std::cell::OnceCell;
use std::collections::btree_map::Entry;

use super::*;
use crate::package_workflow::DependencyContext;

#[cfg(test)]
mod tests;

/// Sources and manifest state for the entries of one check. Create a fresh
/// request after any edit, including one to an open editor document.
pub struct LoadRequest<'a> {
    pub(crate) sources: &'a Sources,
    contexts: BTreeMap<(PathBuf, bool), Context>,
    shared: Option<ParsedFiles>,
    last_entry: bool,
    history: Option<&'a mut SyntaxCache>,
}

pub(super) type ParsedFiles = BTreeMap<PathBuf, Rc<ParsedModule>>;
pub(super) type Index = BTreeMap<String, Vec<PathBuf>>;

pub(super) struct Context {
    pub(super) dependencies: Index,
    pub(super) project: OnceCell<Index>,
    pub(super) excluded: Vec<PathBuf>,
    resolved: DependencyContext,
    pub(super) root_package: String,
    pub(super) package_roots: Vec<(PathBuf, String)>,
}

impl<'a> LoadRequest<'a> {
    /// A package or workspace can check several entries against the same
    /// source snapshot. A standalone check can move every item into the IR.
    pub fn new(sources: &'a Sources) -> Self {
        Self {
            sources,
            contexts: BTreeMap::new(),
            shared: Some(BTreeMap::new()),
            last_entry: false,
            history: None,
        }
    }

    /// Opt in to reusing byte-identical syntax, never a previous resolution.
    pub(crate) fn reusing(mut self, history: &'a mut SyntaxCache) -> Self {
        self.history = Some(history);
        self
    }

    /// Only a folder check can have further entries in this request.
    pub fn for_input(input: &Path, sources: &'a Sources) -> Self {
        if input.is_dir() {
            Self::new(sources)
        } else {
            Self::single(sources)
        }
    }

    /// Release shared trees after loading the next entry but before it
    /// merges the items. This also covers the common one-entry directory.
    pub fn last_entry(&mut self) {
        self.last_entry = true;
    }

    pub(crate) fn single(sources: &'a Sources) -> Self {
        Self {
            shared: None,
            ..Self::new(sources)
        }
    }

    pub(super) fn load(
        &mut self,
        input: &Path,
        options: LoadOptions,
    ) -> anyhow::Result<PackageLoadResult> {
        #[cfg(test)]
        let _recorded = crate::port_corpus::input_in_library("package_loader", input, self.sources);
        let entry = resolve_entry_path(input)?;
        if !entry.is_file() && !self.sources.contains_key(&canonical_or_self(entry.clone())) {
            return Err(missing_program(input, &entry).into());
        }
        let root = find_project_root(&entry);
        let context = match self.contexts.entry((root.clone(), options.offline)) {
            Entry::Occupied(found) => found.into_mut(),
            Entry::Vacant(slot) => {
                let resolved = resolve_dependency_context(
                    &root,
                    PackageOptions {
                        offline: options.offline,
                    },
                )?;
                let mut roots: Vec<_> = resolved
                    .roots
                    .iter()
                    .cloned()
                    .map(canonical_or_self)
                    .collect();
                let mut excluded: Vec<_> = resolved
                    .source_roots
                    .iter()
                    .cloned()
                    .map(canonical_or_self)
                    .collect();
                excluded.sort();
                excluded.dedup();
                let (root_package, package_roots) =
                    package_names(project_dir(&root), &roots, &excluded);
                roots.sort();
                roots.dedup();
                let dependencies = index(&roots, &[], self.sources);
                slot.insert(Context {
                    dependencies,
                    project: OnceCell::new(),
                    excluded,
                    resolved,
                    root_package,
                    package_roots,
                })
            }
        };
        let mut loader = Loader::new(
            project_dir(&root).to_path_buf(),
            entry,
            context,
            self.sources,
            self.shared.as_mut(),
            self.history.as_deref_mut(),
        );
        loader
            .diagnostics
            .extend(context.resolved.diagnostics.iter().cloned());
        loader.is_incomplete = context.resolved.is_incomplete;
        loader.visit_entry()?;
        loader.check_std();
        if std::mem::take(&mut self.last_entry) {
            if let Some(shared) = loader.shared.take() {
                shared.clear();
            }
        }
        Ok(loader.finish())
    }
}

/// Record candidates in the same root and path order as the old eager scan.
/// Only a lookup validates the full declaration and releases its diagnostics.
pub(super) fn index(roots: &[PathBuf], exclusions: &[PathBuf], sources: &Sources) -> Index {
    let mut index = Index::new();
    for root in roots {
        let mut files = Vec::new();
        collect_aic_files(root, &mut files);
        let is_new = |file: &&PathBuf| file.starts_with(root) && !file.exists();
        files.extend(sources.keys().filter(is_new).cloned());
        let files = files
            .into_iter()
            .map(canonical_or_self)
            .collect::<BTreeSet<_>>();
        for file in files {
            if !exclusions.is_empty() && path_matches_any_root(&file, exclusions) {
                continue;
            }
            let on_disk;
            let text = match sources.get(&file) {
                Some(open) => open,
                None => {
                    let Ok(source) = fs::read_to_string(&file) else {
                        continue;
                    };
                    on_disk = source;
                    &on_disk
                }
            };
            if let Some((Some(module), _)) = parser::declarations(text) {
                let candidates = index.entry(module.path.join(".")).or_default();
                if !candidates.contains(&file) {
                    candidates.push(file);
                }
            }
        }
    }
    index
}
