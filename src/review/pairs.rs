//! Which file of the base is which file of the candidate.
//!
//! A file with another path or another module still is the same file. Without this, a change
//! that moves a file and makes a contract weaker would look like a file that is gone and a
//! new file, and the weaker contract would stay hidden.

use std::collections::{BTreeMap, BTreeSet};

use super::version::{repeated_modules, tokens, Function, Source, Version};

pub(super) struct Pairs {
    /// The path in the base, by the path in the candidate.
    old: BTreeMap<String, String>,
    /// The path in the candidate, by the path in the base.
    new: BTreeMap<String, String>,
    /// The modules that more than one file has. A path tells them apart.
    repeated: BTreeSet<String>,
}

impl Pairs {
    pub(super) fn new(old: &Version, new: &Version) -> Self {
        let repeated = repeated_modules(old).into_iter();
        let repeated = repeated.chain(repeated_modules(new));
        let mut pairs = Self {
            old: BTreeMap::new(),
            new: BTreeMap::new(),
            repeated: repeated.map(str::to_string).collect(),
        };
        for path in new
            .sources
            .keys()
            .filter(|it| old.sources.contains_key(*it))
        {
            pairs.add(path, path);
        }
        // The same module in another file.
        for (path, source) in &new.sources {
            let has_module = |it: &&String| {
                let module = &old.sources[*it].module;
                module.is_some() && *module == source.module && !pairs.new.contains_key(*it)
            };
            let is_unique = |it: &String| !pairs.repeated.contains(it);
            if !pairs.old.contains_key(path) && source.module.as_ref().is_some_and(is_unique) {
                if let Some(before) = old.sources.keys().find(has_module) {
                    let before = before.clone();
                    pairs.add(&before, path);
                }
            }
        }
        // Another path and another module with the same functions.
        let mut found = Vec::new();
        for (path, source) in &new.sources {
            if pairs.old.contains_key(path) {
                continue;
            }
            for (before, old_source) in &old.sources {
                if !pairs.new.contains_key(before) {
                    let common = common_functions(old_source, source);
                    let all = old_source.functions.len().max(source.functions.len());
                    if common * 2 >= all && common > 0 {
                        found.push((common * 1000 / all, before.clone(), path.clone()));
                    }
                }
            }
        }
        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| (&a.1, &a.2).cmp(&(&b.1, &b.2))));
        for (_, before, path) in found {
            if !pairs.old.contains_key(&path) && !pairs.new.contains_key(&before) {
                pairs.add(&before, &path);
            }
        }
        pairs
    }

    fn add(&mut self, old: &str, new: &str) {
        self.old.insert(new.to_string(), old.to_string());
        self.new.insert(old.to_string(), new.to_string());
    }

    /// The path in the base for a path in the candidate.
    pub(super) fn old_path(&self, path: &str) -> Option<&str> {
        self.old.get(path).map(String::as_str)
    }

    pub(super) fn new_path(&self, path: &str) -> Option<&str> {
        self.new.get(path).map(String::as_str)
    }

    /// The function of the base that is `func` of the file `path` in the candidate.
    pub(super) fn before<'v>(
        &self,
        old: &'v Version,
        path: &str,
        func: &Function,
    ) -> Option<&'v Function> {
        let source = old.sources.get(self.old_path(path)?)?;
        source.functions.iter().find(|it| it.name == func.name)
    }

    /// The name of the module of `path` in the candidate, which is the same for the file of
    /// the base.
    pub(super) fn label(&self, new: &Version, path: &str) -> String {
        new.sources.get(path).map_or_else(String::new, |source| {
            let name = source.name(path);
            match self.repeated.contains(&name) {
                true => format!("{name} ({path})"),
                false => name,
            }
        })
    }

    pub(super) fn old_label(&self, old: &Version, new: &Version, path: &str) -> String {
        if let Some(path) = self.new_path(path) {
            return self.label(new, path);
        }
        // The candidate has no file for it.
        format!("{} (gone)", old.module(path))
    }
}

fn common_functions(old: &Source, new: &Source) -> usize {
    let names = |source: &Source| {
        let names = source.functions.iter().map(|it| it.name.clone());
        names.collect::<BTreeSet<_>>()
    };
    names(old).intersection(&names(new)).count()
}

/// Whether two files are the same, apart from the names of their modules.
pub(super) fn is_same_content(old: &Source, new: &Source) -> bool {
    let content = |source: &Source| {
        let module = source.program.as_ref().and_then(|it| it.module.as_ref());
        let start = module.map_or(0, |it| it.span.end);
        tokens(&source.text[start..])
    };
    content(old) == content(new)
}
