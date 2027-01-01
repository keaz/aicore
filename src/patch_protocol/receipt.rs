//! The receipt of a preview: everything that the edits of the preview depend on. An
//! apply with the receipt writes nothing when one of these things is different now.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{
    display_path, PatchConflict, PatchDocument, PatchOperation, PatchedProject,
    GUARDED_PROTOCOL_VERSION,
};
use crate::package_workflow::{collect_project_sources, package_files};

const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The digest of each file, or nothing for a path without a file.
type Files = BTreeMap<String, Option<String>>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PatchReceipt {
    pub protocol_version: String,
    /// The version of the `liyana` that made the preview.
    pub compiler: String,
    pub project_root: String,
    /// The digest of the operations in their order.
    pub operations: String,
    /// The digest of the texts that the patch gives its files.
    pub edits: String,
    /// The files that the patch changes or creates, the files that it searched for a
    /// symbol, and the files that the type check read.
    pub files: Files,
}

/// Why a receipt does not allow an apply.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum StaleReason {
    /// The document has no receipt.
    Missing,
    /// The receipt has another form.
    Malformed,
    OtherCompiler,
    OtherProject,
    OtherOperations,
    FilesChanged,
    /// There are files now that the preview did not find.
    FilesAdded,
    FilesRemoved,
    OtherEdits,
}

/// What a conflict about a receipt says in addition.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StalePreview {
    pub reason: StaleReason,
    /// The files that are different now.
    pub paths: Vec<String>,
    pub recovery: Recovery,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Recovery {
    PreviewAgain,
}

/// The error of a document whose operations are right and whose receipt is not.
#[derive(Debug)]
pub(super) struct MalformedReceipt(pub String);

impl fmt::Display for MalformedReceipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the receipt cannot be read: {}", self.0)
    }
}

impl std::error::Error for MalformedReceipt {}

/// The receipt of the last document that `project` applied.
pub(super) fn receipt_of(project: &PatchedProject, document: &PatchDocument) -> PatchReceipt {
    let mut files = Files::new();
    let mut texts = Vec::new();
    for (path, state) in &project.files {
        let original = state.original.as_ref();
        let label = display_path(path);
        if original != Some(&state.current) {
            texts.push((label.clone(), digest(state.current.as_bytes())));
        }
        files.insert(label, original.map(|text| digest(text.as_bytes())));
    }
    let mut others: BTreeSet<PathBuf> = project.checked.iter().map(PathBuf::from).collect();
    others.extend(package_files(&project.root));
    if searches_project(document) {
        others.extend(project_sources(&project.root));
    }
    for path in others {
        let label = display_path(&path);
        files.entry(label).or_insert_with(|| digest_on_disk(&path));
    }
    PatchReceipt {
        edits: digest_of_json(&texts),
        files,
        ..without_files(&project.root, document)
    }
}

/// The receipt that `project_root` and `document` have before a file is read.
fn without_files(project_root: &Path, document: &PatchDocument) -> PatchReceipt {
    PatchReceipt {
        protocol_version: GUARDED_PROTOCOL_VERSION.to_string(),
        compiler: COMPILER_VERSION.to_string(),
        project_root: display_path(project_root),
        operations: digest_of_json(&document.operations),
        edits: String::new(),
        files: Files::new(),
    }
}

/// Checks the receipt of `document` before its operations are planned.
pub(super) fn check_document(
    project_root: &Path,
    document: &PatchDocument,
) -> Result<(), Vec<PatchConflict>> {
    let Some(receipt) = &document.receipt else {
        let message = "the document has no `receipt` of a preview".to_string();
        return Err(vec![stale(StaleReason::Missing, message, Vec::new())]);
    };
    let now = without_files(project_root, document);
    let mut conflicts = Vec::new();
    let mut add = |reason, message| conflicts.push(stale(reason, message, Vec::new()));
    let version = |it: &PatchReceipt| format!("liyana {} ({})", it.compiler, it.protocol_version);
    if version(receipt) != version(&now) {
        let message = format!(
            "the preview is from {}, and this is {}",
            version(receipt),
            version(&now)
        );
        add(StaleReason::OtherCompiler, message);
    }
    if receipt.project_root != now.project_root {
        let message = format!(
            "the preview is for the project {}, and this is {}",
            receipt.project_root, now.project_root
        );
        add(StaleReason::OtherProject, message);
    }
    if receipt.operations != now.operations {
        let message = "the operations or their order are not those of the preview".to_string();
        add(StaleReason::OtherOperations, message);
    }
    match conflicts.is_empty() {
        true => receipt.check_files(project_root, document),
        false => Err(conflicts),
    }
}

impl PatchReceipt {
    /// Checks that the files on the disk are the ones of the receipt.
    pub(super) fn check_files(
        &self,
        project_root: &Path,
        document: &PatchDocument,
    ) -> Result<(), Vec<PatchConflict>> {
        let mut paths: BTreeSet<PathBuf> = self.files.keys().map(PathBuf::from).collect();
        if searches_project(document) {
            paths.extend(project_sources(project_root));
        }
        let on_disk = |path: PathBuf| (display_path(&path), digest_on_disk(&path));
        self.compare_files(&paths.into_iter().map(on_disk).collect())
    }

    /// Checks that a patch that was planned again is the one of the preview.
    pub(super) fn check_same(&self, now: &PatchReceipt) -> Result<(), Vec<PatchConflict>> {
        self.compare_files(&now.files)?;
        if self.edits != now.edits {
            let message = "the edits are not those of the preview".to_string();
            return Err(vec![stale(StaleReason::OtherEdits, message, Vec::new())]);
        }
        Ok(())
    }

    fn compare_files(&self, now: &Files) -> Result<(), Vec<PatchConflict>> {
        let mut found = BTreeMap::<StaleReason, Vec<String>>::new();
        let paths: BTreeSet<&String> = self.files.keys().chain(now.keys()).collect();
        for path in paths {
            let (before, after) = (self.files.get(path), now.get(path));
            let reason = match (before, after) {
                _ if before == after => continue,
                (Some(Some(_)), Some(Some(_))) => StaleReason::FilesChanged,
                (_, Some(Some(_))) => StaleReason::FilesAdded,
                _ => StaleReason::FilesRemoved,
            };
            found.entry(reason).or_default().push(path.clone());
        }
        if found.is_empty() {
            return Ok(());
        }
        let describe = |(reason, paths): (StaleReason, Vec<String>)| {
            let what = match reason {
                StaleReason::FilesAdded => "there are files that the preview did not have",
                StaleReason::FilesRemoved => "files of the preview are gone",
                _ => "files changed after the preview",
            };
            let shown = paths[..paths.len().min(3)].join(", ");
            let rest = match paths.len() {
                0..=3 => String::new(),
                count => format!(" and {} more", count - 3),
            };
            stale(reason, format!("{what}: {shown}{rest}"), paths)
        };
        Err(found.into_iter().map(describe).collect())
    }
}

/// The conflict of a receipt that does not allow the apply. It is about the document and
/// not about one of its operations.
pub(super) fn stale(reason: StaleReason, message: String, paths: Vec<String>) -> PatchConflict {
    PatchConflict {
        operation_index: 0,
        kind: "receipt".to_string(),
        message: format!(
            "{message}. No file is changed: make a new preview with `liyana patch --preview --protocol {GUARDED_PROTOCOL_VERSION} --json`"
        ),
        file: paths.first().cloned(),
        stale: Some(StalePreview {
            reason,
            paths,
            recovery: Recovery::PreviewAgain,
        }),
    }
}

/// An operation looks for the file of its symbol, so each source file of the project
/// matters, and a new one too.
fn searches_project(document: &PatchDocument) -> bool {
    let searches = |operation: &PatchOperation| {
        let target = operation.target();
        target.file.is_none() && target.symbol.is_some()
    };
    document.operations.iter().any(searches)
}

fn project_sources(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    // A folder that cannot be read ends the search. The planning says so.
    let _ = collect_project_sources(root, &mut files);
    files
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn digest_of_json(value: &impl Serialize) -> String {
    // The operations have only texts, numbers and lists.
    digest(&serde_json::to_vec(value).unwrap_or_default())
}

fn digest_on_disk(path: &Path) -> Option<String> {
    match fs::read(path) {
        Ok(bytes) => Some(digest(&bytes)),
        Err(_) if fs::symlink_metadata(path).is_err() => None,
        Err(_) => Some("unreadable".to_string()),
    }
}
