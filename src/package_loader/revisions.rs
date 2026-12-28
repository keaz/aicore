//! Syntax from earlier editor requests. A path alone is never a hit. The
//! caller still reads the current source, resolves all names in the current
//! context and checks the whole program when any input changes.

use super::*;

const MAX_FILES: usize = 128;
const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct SyntaxCache {
    // At most one revision of each canonical path. The byte budget counts
    // source text, not the size of the allocated trees.
    files: BTreeMap<PathBuf, (Box<str>, Rc<ParsedModule>)>,
    source_bytes: usize,
    #[cfg(test)]
    pub(crate) hits: usize,
}

impl SyntaxCache {
    pub(super) fn parse(
        &mut self,
        path: &Path,
        source: &str,
        parse: impl FnOnce() -> Rc<ParsedModule>,
    ) -> Rc<ParsedModule> {
        if let Some((text, tree)) = self.files.get(path) {
            if text.as_ref() == source {
                #[cfg(test)]
                {
                    self.hits += 1;
                }
                return Rc::clone(tree);
            }
        }
        if let Some((old, _)) = self.files.remove(path) {
            self.source_bytes -= old.len();
        }
        let tree = parse();
        if source.len() <= MAX_SOURCE_BYTES {
            if self.files.len() == MAX_FILES || self.source_bytes + source.len() > MAX_SOURCE_BYTES
            {
                self.files.clear();
                self.source_bytes = 0;
            }
            self.files
                .insert(path.to_owned(), (source.into(), Rc::clone(&tree)));
            self.source_bytes += source.len();
        }
        tree
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syntax_is_scoped_to_a_file_and_its_exact_source_and_has_a_bound() {
        let mut cache = SyntaxCache::default();
        let tree = || {
            Rc::new(ParsedModule {
                program: None,
                diagnostics: Vec::new(),
                names_collections: false,
            })
        };
        let path = Path::new("a.aic");
        let one = cache.parse(path, "one", tree);
        let hit = cache.parse(path, "one", tree);
        assert!(Rc::ptr_eq(&one, &hit));
        let two = cache.parse(path, "two", tree);
        assert!(!Rc::ptr_eq(&one, &two));
        assert_eq!(cache.source_bytes, 3);
        let other = cache.parse(Path::new("b.aic"), "two", tree);
        assert!(!Rc::ptr_eq(&two, &other));
        assert_eq!(cache.hits, 1);
        for n in 0..2 * MAX_FILES {
            cache.parse(&PathBuf::from(format!("file{n}.aic")), "tree", tree);
            assert!(cache.files.len() <= MAX_FILES);
        }
        cache.parse(path, &"x".repeat(MAX_SOURCE_BYTES), tree);
        assert_eq!(cache.files.len(), 1);
        cache.parse(path, &"x".repeat(MAX_SOURCE_BYTES + 1), tree);
        assert_eq!(cache.source_bytes, 0);
        assert!(cache.files.is_empty());
    }
}
