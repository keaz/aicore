//! The pages of a context report: which part of each section an answer has, and the cursor
//! that gives the next part.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::str::FromStr;

use anyhow::bail;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::machine_paths::{canonical_machine_path_buf, normalize_separators_path};
use crate::symbol_query::SymbolIndexWarning;

/// How many characters of a digest a cursor has.
const DIGEST_LEN: usize = 16;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    Dependencies,
    Callers,
    RelatedTests,
}

impl Section {
    const ALL: [Self; 3] = [Self::Dependencies, Self::Callers, Self::RelatedTests];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dependencies => "dependencies",
            Self::Callers => "callers",
            Self::RelatedTests => "related_tests",
        }
    }
}

/// What version 1.1 of the report has in addition.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ContextPages {
    /// The digest of all files that the report depends on.
    pub revision: String,
    pub sections: BTreeMap<Section, Page>,
    /// The files with errors. The report has nothing of what they contain. A report for a
    /// cursor does not repeat them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skipped_files: Vec<SymbolIndexWarning>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Page {
    /// The entries of the section before this page.
    pub offset: usize,
    pub returned: usize,
    /// All entries of the section at the depth of the query.
    pub total: usize,
    /// No entry of the section comes after this page.
    pub complete: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(flatten)]
    pub reach: Reach,
}

/// What a section leaves out, on all of its pages.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Reach {
    /// A greater depth gives more entries.
    pub beyond_depth: bool,
    /// The modules outside of the project, such as those of `std`, with functions that belong
    /// to the section.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_modules: Vec<String>,
}

/// The place where the next page of a section starts. A client gives it back as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    section: Section,
    offset: usize,
    query: String,
    state: String,
}

impl fmt::Display for Cursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let section = self.section.as_str();
        write!(f, "{section}.{}.{}.{}", self.offset, self.query, self.state)
    }
}

impl FromStr for Cursor {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let read = || {
            let [section, offset, query, state] = raw.split('.').collect::<Vec<_>>()[..] else {
                return None;
            };
            let is_digest = |text: &str| {
                text.len() == DIGEST_LEN && text.bytes().all(|byte| byte.is_ascii_hexdigit())
            };
            Some(Self {
                section: Section::ALL.into_iter().find(|it| it.as_str() == section)?,
                offset: offset.parse().ok().filter(|offset| *offset > 0)?,
                query: Some(query).filter(|it| is_digest(it))?.to_string(),
                state: Some(state).filter(|it| is_digest(it))?.to_string(),
            })
        };
        read()
            .ok_or_else(|| "this is not the `next_cursor` of a `liyana context` answer".to_string())
    }
}

/// Cuts the sections of one report into pages.
pub(super) struct Cutter<'a> {
    pub limit: Option<usize>,
    pub cursor: Option<&'a Cursor>,
    /// The digest of what the caller asks for.
    pub query: String,
    pub pages: ContextPages,
}

impl Cutter<'_> {
    /// The page of `entries`, which are the whole section in its order. Nothing when the
    /// cursor belongs to another section.
    pub(super) fn cut<T: Serialize>(
        &mut self,
        section: Section,
        mut entries: Vec<T>,
        reach: Reach,
    ) -> anyhow::Result<Option<Vec<T>>> {
        let total = entries.len();
        // The files can change while the report is made, so the entries count too.
        let state = digest(&(env!("CARGO_PKG_VERSION"), &self.pages.revision, &entries));
        let state = state[..DIGEST_LEN].to_string();
        let query = self.query[..DIGEST_LEN].to_string();
        let offset = match self.cursor {
            None => 0,
            Some(cursor) if cursor.section != section => return Ok(None),
            Some(cursor) if cursor.query != query => bail!(
                "the cursor belongs to another query: repeat the target, `--depth` and `--project` of the answer that has it"
            ),
            Some(cursor) if cursor.state != state || cursor.offset >= total => bail!(
                "the cursor is out of date, because the project or `liyana` changed after the answer that has it: start again without `--cursor`"
            ),
            Some(cursor) => cursor.offset,
        };
        let end = self
            .limit
            .map_or(total, |limit| offset.saturating_add(limit).min(total));
        let next = Cursor {
            section,
            offset: end,
            query,
            state,
        };
        let page = Page {
            offset,
            returned: end - offset,
            total,
            complete: end == total,
            next_cursor: (end < total).then(|| next.to_string()),
            reach,
        };
        self.pages.sections.insert(section, page);
        entries.truncate(end);
        entries.drain(..offset);
        Ok(Some(entries))
    }
}

pub(super) fn digest(value: &impl Serialize) -> String {
    // The values have only texts, numbers and lists.
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    format!("{:x}", Sha256::digest(bytes))
}

/// The digest of the names and the texts of `files`.
pub(super) fn revision_of(files: BTreeSet<PathBuf>) -> String {
    let mut all = Sha256::new();
    // Discovery may return a relative path while the resolver returns the
    // same input as an absolute path. Canonicalize before sorting and dedup.
    let canonical: BTreeSet<_> = files
        .iter()
        .map(|p| canonical_machine_path_buf(p))
        .collect();
    for file in canonical {
        let text = fs::read(&file).ok().map(Sha256::digest);
        all.update(normalize_separators_path(&file));
        all.update([0, u8::from(text.is_some())]);
        all.update(text.unwrap_or_default());
    }
    format!("{:x}", all.finalize())
}
