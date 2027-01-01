use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::ast;
use crate::contracts::trial::Trial;
use crate::diagnostics::Diagnostic;
use crate::driver::FrontendOptions;
use crate::full_check::{complete_check, Steps};
use crate::machine_paths;
use crate::package_check::{check_package, packages_of};
use crate::package_loader::LoadRequest;
use crate::package_loader::{is_there, source_text, Sources};
use crate::package_workflow::{collect_project_sources, read_manifest};
use crate::project_files::ProjectFile;
use crate::project_root::find_manifest_root;
use crate::source_files::{self, is_source, with_other_ending, MAIN_FILES};
use crate::spec_files::is_spec_file;
use crate::symbol_query::{self, SymbolKind, SymbolRecord};
use crate::synthesize;

mod edits;
mod receipt;
mod write;

use edits::{
    item_name, layout, normalize_ws, NewArm, NewSignature, Plan, SourceFile, Tails, TextEdit,
};
use receipt::MalformedReceipt;
pub use receipt::{PatchReceipt, Recovery, StalePreview, StaleReason};

const PATCH_PROTOCOL_VERSION: &str = "1.0";
/// The version with receipts. A preview gives one, and an apply needs it.
const GUARDED_PROTOCOL_VERSION: &str = "1.1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchMode {
    Preview,
    Apply,
}

impl PatchMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PatchMode::Preview => "preview",
            PatchMode::Apply => "apply",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PatchDocument {
    pub operations: Vec<PatchOperation>,
    /// The receipt of the preview that an apply has to agree with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<PatchReceipt>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PatchOperation {
    AddFunction {
        #[serde(default)]
        target_file: Option<String>,
        #[serde(default)]
        after_symbol: Option<String>,
        function: PatchFunctionSpec,
    },
    /// Adds the items in `source`, such as a `const` or a struct.
    AddItem {
        #[serde(default)]
        target_file: Option<String>,
        #[serde(default)]
        after_symbol: Option<String>,
        source: String,
    },
    AddImport {
        #[serde(default)]
        target_file: Option<String>,
        module: String,
    },
    AddDocComment {
        #[serde(default)]
        target_file: Option<String>,
        symbol: String,
        #[serde(default)]
        text: String,
        /// The text takes the place of the old comment. An empty one removes the comment.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        replace: bool,
    },
    /// Changes the parts of a function before its body. A part that is left out stays, and
    /// an empty list or text removes a clause.
    ReplaceSignature {
        #[serde(default)]
        target_file: Option<String>,
        target_function: String,
        #[serde(default)]
        params: Option<Vec<PatchParamSpec>>,
        #[serde(default)]
        return_type: Option<String>,
        #[serde(default)]
        effects: Option<Vec<String>>,
        #[serde(default)]
        capabilities: Option<Vec<String>>,
        #[serde(default)]
        requires: Option<String>,
        #[serde(default)]
        ensures: Option<String>,
    },
    /// Gives an item or a method the text in `source`.
    ReplaceItem {
        #[serde(default)]
        target_file: Option<String>,
        symbol: String,
        source: String,
    },
    /// Removes an item or a method with its attributes and its comment, or an import.
    RemoveItem {
        #[serde(default)]
        target_file: Option<String>,
        #[serde(default)]
        symbol: Option<String>,
        #[serde(default)]
        import: Option<String>,
    },
    ReplaceFunctionBody {
        #[serde(default)]
        target_file: Option<String>,
        target_function: String,
        new_body: String,
    },
    AddMatchArm {
        #[serde(default)]
        target_file: Option<String>,
        target_function: String,
        match_index: usize,
        arm_pattern: String,
        body: String,
        #[serde(default)]
        after_pattern: Option<String>,
        #[serde(default)]
        before_pattern: Option<String>,
    },
    /// Changes the pattern of an arm, its body, or both.
    ModifyMatchArm {
        #[serde(default)]
        target_file: Option<String>,
        target_function: String,
        match_index: usize,
        arm_pattern: String,
        #[serde(default)]
        new_pattern: Option<String>,
        #[serde(default)]
        new_body: Option<String>,
    },
    AddField {
        #[serde(default)]
        target_file: Option<String>,
        target_struct: String,
        field: PatchFieldSpec,
    },
    CreateFile {
        target_file: String,
        content: String,
    },
}

/// The kinds that an operation can name: `impl` blocks by their head, methods as
/// `Type::method`, and the others by their name.
const ITEM_KINDS: &[SymbolKind] = &[
    SymbolKind::Function,
    SymbolKind::Struct,
    SymbolKind::Enum,
    SymbolKind::Trait,
    SymbolKind::Effect,
    SymbolKind::Type,
    SymbolKind::Const,
    SymbolKind::Impl,
];

/// The file and the symbol that an operation names.
pub(crate) struct PatchTarget<'a> {
    pub file: Option<&'a str>,
    pub symbol: Option<&'a str>,
    /// What `symbol` can be.
    pub kinds: &'static [SymbolKind],
}

impl PatchOperation {
    fn kind(&self) -> &'static str {
        match self {
            Self::AddFunction { .. } => "add_function",
            Self::AddItem { .. } => "add_item",
            Self::AddImport { .. } => "add_import",
            Self::AddDocComment { .. } => "add_doc_comment",
            Self::ReplaceFunctionBody { .. } => "replace_function_body",
            Self::ReplaceSignature { .. } => "replace_signature",
            Self::ReplaceItem { .. } => "replace_item",
            Self::RemoveItem { .. } => "remove_item",
            Self::AddMatchArm { .. } => "add_match_arm",
            Self::ModifyMatchArm { .. } => "modify_match_arm",
            Self::AddField { .. } => "add_field",
            Self::CreateFile { .. } => "create_file",
        }
    }

    /// The kinds and the names of the items that the operation adds.
    pub(crate) fn new_items(&self) -> Result<Vec<(SymbolKind, String)>, String> {
        let owner = self.target().symbol.and_then(|it| it.rsplit_once("::"));
        let owner = owner.map(|(owner, _)| owner.trim());
        let file = match self {
            Self::AddFunction { function, .. } => {
                let name = function.name.trim();
                if name.is_empty() {
                    return Err("add_function requires non-empty `function.name`".to_string());
                }
                let name = owner.map_or(name.to_string(), |owner| format!("{owner}::{name}"));
                return Ok(vec![(SymbolKind::Function, name)]);
            }
            Self::AddItem { source, .. } => match owner {
                Some(owner) => {
                    let names = edits::new_methods(source, "add_item")?.into_iter();
                    let names =
                        names.map(|name| (SymbolKind::Function, format!("{owner}::{name}")));
                    return Ok(names.collect());
                }
                None => edits::new_items(source, "add_item")?,
            },
            Self::CreateFile { content, .. } if is_spec_file(content) => return Ok(Vec::new()),
            Self::CreateFile { content, .. } => SourceFile::parse("content", content)?,
            _ => return Ok(Vec::new()),
        };
        let describe = |item: &ast::Item| {
            let name = item_name(item).to_string();
            match item {
                ast::Item::Function(it) if ast::decode_internal_const(&it.name).is_some() => {
                    (SymbolKind::Const, name)
                }
                ast::Item::Function(it) if ast::decode_internal_type_alias(&it.name).is_some() => {
                    (SymbolKind::Type, name)
                }
                ast::Item::Function(_) => (SymbolKind::Function, name),
                ast::Item::Struct(_) => (SymbolKind::Struct, name),
                ast::Item::Enum(_) => (SymbolKind::Enum, name),
                ast::Item::Trait(_) => (SymbolKind::Trait, name),
                ast::Item::Effect(_) => (SymbolKind::Effect, name),
                ast::Item::Impl(_) => (SymbolKind::Impl, file.head_of_item(item)),
            }
        };
        Ok(file.written_items().map(describe).collect())
    }

    pub(crate) fn target(&self) -> PatchTarget<'_> {
        const FUNCTION: &[SymbolKind] = &[SymbolKind::Function];
        let (file, symbol, kinds) = match self {
            Self::AddFunction {
                target_file,
                after_symbol,
                ..
            }
            | Self::AddItem {
                target_file,
                after_symbol,
                ..
            } => (target_file.as_ref(), after_symbol.as_ref(), ITEM_KINDS),
            Self::AddImport { target_file, .. } => (target_file.as_ref(), None, ITEM_KINDS),
            Self::AddDocComment {
                target_file,
                symbol,
                ..
            }
            | Self::ReplaceItem {
                target_file,
                symbol,
                ..
            } => (target_file.as_ref(), Some(symbol), ITEM_KINDS),
            Self::RemoveItem {
                target_file,
                symbol,
                ..
            } => (target_file.as_ref(), symbol.as_ref(), ITEM_KINDS),
            Self::ReplaceSignature {
                target_file,
                target_function,
                ..
            }
            | Self::ReplaceFunctionBody {
                target_file,
                target_function,
                ..
            }
            | Self::AddMatchArm {
                target_file,
                target_function,
                ..
            }
            | Self::ModifyMatchArm {
                target_file,
                target_function,
                ..
            } => (target_file.as_ref(), Some(target_function), FUNCTION),
            Self::AddField {
                target_file,
                target_struct,
                ..
            } => (
                target_file.as_ref(),
                Some(target_struct),
                &[SymbolKind::Struct] as _,
            ),
            Self::CreateFile { target_file, .. } => (Some(target_file), None, ITEM_KINDS),
        };
        PatchTarget {
            file: file.map(String::as_str),
            symbol: symbol.map(|symbol| symbol.trim()),
            kinds,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum PatchVisibility {
    #[default]
    #[serde(rename = "priv")]
    Private,
    #[serde(rename = "pub")]
    Public,
    #[serde(rename = "pub(crate)")]
    Crate,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PatchFunctionSpec {
    pub name: String,
    #[serde(default)]
    pub visibility: PatchVisibility,
    #[serde(default)]
    pub params: Vec<PatchParamSpec>,
    pub return_type: String,
    pub body: String,
    #[serde(default)]
    pub effects: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub requires: Option<String>,
    #[serde(default)]
    pub ensures: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PatchParamSpec {
    pub name: String,
    /// Only a receiver (`self`, `&self`, `&mut self`) can be without it.
    #[serde(default)]
    pub ty: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PatchFieldSpec {
    pub name: String,
    pub ty: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PatchEdit {
    pub file: String,
    pub start: usize,
    pub end: usize,
    pub replacement: String,
    pub message: String,
    pub operation_index: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PatchPreview {
    pub file: String,
    pub start: usize,
    pub end: usize,
    pub before: String,
    pub after: String,
    pub message: String,
    pub operation_index: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PatchConflict {
    pub operation_index: usize,
    pub kind: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// For a conflict of the kind `receipt`.
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub stale: Option<StalePreview>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PatchResponse {
    pub protocol_version: String,
    pub phase: String,
    pub mode: String,
    pub ok: bool,
    pub files_changed: Vec<String>,
    pub applied_edits: Vec<PatchEdit>,
    pub conflicts: Vec<PatchConflict>,
    pub previews: Vec<PatchPreview>,
    /// For the apply of this preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<PatchReceipt>,
}

/// A project with the changes of patch documents that are not on the disk.
pub struct PatchedProject {
    root: PathBuf,
    /// The files that a document changed or read.
    files: BTreeMap<PathBuf, FileState>,
    /// The symbols of the files on the disk, once an operation needs them.
    symbols: Option<Vec<SymbolRecord>>,
    /// The files that the type checks read.
    checked: BTreeSet<String>,
}

#[derive(Debug, Clone)]
struct FileState {
    /// The text on the disk. Nothing for a file that a document creates.
    original: Option<String>,
    current: String,
}

/// The immediate before and after of one document, even when semantic
/// validation subsequently rejects its candidate. For review only.
pub(crate) struct DocumentChange {
    pub path: PathBuf,
    pub before: Option<String>,
    pub after: String,
}

/// What the operations of one document did so far.
#[derive(Default)]
struct Progress {
    tails: BTreeMap<PathBuf, Tails>,
    /// The operation of each target: a document changes a target only once.
    targets: BTreeMap<String, usize>,
    /// The last operation that changed an arm in each function.
    changed_arms: BTreeMap<String, usize>,
    /// The last operation that changed or added each declaration or a part of it.
    changed: BTreeMap<String, usize>,
    /// The names of the declarations that are gone or have another form now. A program that
    /// the patch does not change can use them.
    names: BTreeSet<String>,
    /// The texts after each operation.
    steps: Vec<Sources>,
}

/// An error of the project with the texts of a patch.
#[derive(Debug, Clone)]
struct ProjectError {
    /// The code, the text and the file, which stay when the lines above get other ones.
    key: (String, String),
    /// The message, with the line in the new text.
    text: String,
}

/// The errors of a program, and the files that its check read.
struct Check {
    /// The main file of the program.
    program: String,
    errors: Vec<ProjectError>,
    module_files: BTreeMap<String, String>,
    files: BTreeSet<String>,
}

/// The first program with errors that a search looks for.
struct FoundErrors {
    program: String,
    errors: Vec<ProjectError>,
}

pub fn read_patch_document(path: &Path) -> anyhow::Result<PatchDocument> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read patch document {}", path.display()))?;
    let parsed = parse_document(&raw)
        .with_context(|| format!("failed to parse patch document {}", path.display()))?;

    if parsed.operations.is_empty() {
        anyhow::bail!("patch document must contain at least one operation");
    }

    Ok(parsed)
}

/// The document in `raw`. An error in the receipt alone is a [`MalformedReceipt`].
fn parse_document(raw: &str) -> anyhow::Result<PatchDocument> {
    let error = match serde_json::from_str(raw) {
        Ok(document) => return Ok(document),
        Err(error) => error,
    };
    let is_right_without_receipt = || {
        let mut value: serde_json::Value = serde_json::from_str(raw).ok()?;
        value.as_object_mut()?.remove("receipt")?;
        serde_json::from_value::<PatchDocument>(value).ok()
    };
    Err(match is_right_without_receipt() {
        Some(_) => MalformedReceipt(error.to_string()).into(),
        None => error.into(),
    })
}

/// `is_guarded` asks for the version with receipts: the preview gives one, and the apply
/// refuses a document without one. A document with a receipt always has this version.
pub fn run_patch(
    project_root: &Path,
    patch_path: &Path,
    mode: PatchMode,
    is_guarded: bool,
) -> anyhow::Result<PatchResponse> {
    let error = match read_patch_document(patch_path) {
        Ok(document) => return apply_patch_document(project_root, &document, mode, is_guarded),
        Err(error) => error,
    };
    let malformed = error.downcast_ref::<MalformedReceipt>();
    let conflict = match malformed {
        Some(error) => receipt::stale(StaleReason::Malformed, error.to_string(), Vec::new()),
        None => conflict(0, "document", format!("{error:#}"), Some(patch_path)),
    };
    Ok(PatchResponse {
        conflicts: vec![conflict],
        ..empty_response(mode, is_guarded || malformed.is_some())
    })
}

pub fn apply_patch_document(
    project_root: &Path,
    document: &PatchDocument,
    mode: PatchMode,
    is_guarded: bool,
) -> anyhow::Result<PatchResponse> {
    let is_guarded = is_guarded || document.receipt.is_some();
    let mut project = PatchedProject::new(project_root);
    let empty = empty_response(mode, is_guarded);
    if mode == PatchMode::Apply && is_guarded {
        if let Err(conflicts) = receipt::check_document(&project.root, document) {
            return Ok(PatchResponse { conflicts, ..empty });
        }
    }
    let mut response = PatchResponse {
        protocol_version: empty.protocol_version,
        mode: empty.mode,
        ..project.apply(document)
    };
    if !response.ok {
        return Ok(response);
    }
    let now = is_guarded.then(|| receipt::receipt_of(&project, document));
    if mode == PatchMode::Preview {
        response.receipt = now;
        return Ok(response);
    }
    let writes = project.writes(&response.applied_edits);
    let result = match (&document.receipt, now) {
        (Some(receipt), Some(now)) => receipt.check_same(&now).and_then(|()| {
            write::write_files(&writes, || receipt.check_files(&project.root, document))
        }),
        _ => write::write_files(&writes, || Ok(())),
    };
    if let Err(conflicts) = result {
        response.ok = false;
        response.files_changed.clear();
        response.conflicts = conflicts;
    }
    Ok(response)
}

/// Says why the receipt of `document`, if it has one, does not allow to apply it.
pub fn check_receipt(project_root: &Path, document: &PatchDocument) -> Vec<PatchConflict> {
    if document.receipt.is_none() {
        return Vec::new();
    }
    let project_root = machine_paths::canonical_machine_path_buf(project_root);
    let result = receipt::check_document(&project_root, document);
    result.err().unwrap_or_default()
}

impl PatchedProject {
    pub fn new(project_root: &Path) -> Self {
        Self {
            root: machine_paths::canonical_machine_path_buf(project_root),
            files: BTreeMap::new(),
            symbols: None,
            checked: BTreeSet::new(),
        }
    }

    /// All module and package inputs read while checking this overlay.
    pub(crate) fn checked_paths(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.checked.iter().map(PathBuf::from)
    }

    /// Compare the final overlay with the original disk view, including absences.
    pub(crate) fn changes(&self) -> impl Iterator<Item = (&Path, Option<&str>, &str)> {
        self.files.iter().filter_map(|(path, file)| {
            let original = file.original.as_deref();
            let current = file.current.as_str();
            (original != Some(current)).then_some((path.as_path(), original, current))
        })
    }

    /// The texts of the files that a document changed.
    pub fn sources(&self) -> Sources {
        let files = self.files.iter();
        files
            .map(|(path, state)| (path.clone(), state.current.clone()))
            .collect()
    }

    /// Changes the project as the document says. A document with a conflict changes
    /// nothing. The response is the one of a preview.
    pub fn apply(&mut self, document: &PatchDocument) -> PatchResponse {
        self.apply_with_changes(document, None)
    }

    pub(crate) fn apply_with_changes(
        &mut self,
        document: &PatchDocument,
        changes: Option<&mut Vec<DocumentChange>>,
    ) -> PatchResponse {
        let files_before = self.files.clone();
        let before = self.sources();
        let mut progress = Progress::default();
        let mut response = empty_response(PatchMode::Preview, false);
        for (operation_index, operation) in document.operations.iter().enumerate() {
            match self.apply_operation(operation_index, operation, &mut progress) {
                Ok((edits, previews)) => {
                    response.applied_edits.extend(edits);
                    response.previews.extend(previews);
                }
                Err(conflict) => response.conflicts.push(conflict),
            }
            progress.steps.push(self.sources());
        }

        let is_changed = |(path, state): &(&PathBuf, &FileState)| {
            let old = files_before.get(*path).map(|it| Some(&it.current));
            old.unwrap_or(state.original.as_ref()) != Some(&state.current)
        };
        let changed = self.files.iter().filter(is_changed);
        let changed: Vec<PathBuf> = changed.map(|(path, _)| path.clone()).collect();
        if let Some(changes) = changes {
            for path in &changed {
                let file = &self.files[path];
                let before = files_before
                    .get(path)
                    .map(|v| &v.current)
                    .or(file.original.as_ref());
                changes.push(DocumentChange {
                    path: path.clone(),
                    before: before.cloned(),
                    after: file.current.clone(),
                });
            }
        }
        // Without one of the operations, an error says little about the others.
        if response.conflicts.is_empty() {
            match self.check(&changed, &before, &progress) {
                Ok(files) => self.checked.extend(files),
                Err((operation_index, message)) => {
                    let edits = &mut response.applied_edits.iter();
                    let file = edits.find(|edit| edit.operation_index == operation_index);
                    let file = file.map(|edit| Path::new(&edit.file));
                    let conflict = conflict(operation_index, "validate_semantics", message, file);
                    response.conflicts.push(conflict);
                }
            }
        }
        response.ok = response.conflicts.is_empty();
        if response.ok {
            response.files_changed = changed.iter().map(|path| display_path(path)).collect();
            response.files_changed.sort();
        } else {
            self.files = files_before;
        }
        response
    }

    fn apply_operation(
        &mut self,
        operation_index: usize,
        operation: &PatchOperation,
        progress: &mut Progress,
    ) -> Result<(Vec<PatchEdit>, Vec<PatchPreview>), PatchConflict> {
        if let PatchOperation::CreateFile {
            target_file,
            content,
        } = operation
        {
            let mut content = content.clone();
            let path = self
                .new_file(target_file)
                .map_err(|message| conflict(operation_index, "resolve_target", message, None))?;
            let label = display_path(&path);
            // The check after the last operation knows the types that a spec names.
            if !is_spec_file(&content) {
                SourceFile::parse(&label, &content).map_err(|message| {
                    conflict(operation_index, "validate", message, Some(&path))
                })?;
                content = layout::file(&content);
            }
            let state = FileState {
                original: None,
                current: content.clone(),
            };
            self.files.insert(path, state);
            let edit = TextEdit {
                start: 0,
                end: 0,
                replacement: content,
                message: format!("create file `{target_file}`"),
            };
            return Ok(describe_edits(&label, "", vec![edit], operation_index));
        }

        let path = self
            .target_file(operation)
            .map_err(|message| conflict(operation_index, "resolve_target", message, None))?;
        let conflict =
            |kind: &str, message: String| conflict(operation_index, kind, message, Some(&path));
        let label = display_path(&path);
        let source = self
            .text(&path)
            .map_err(|message| conflict("read_file", message))?;
        let file = SourceFile::parse(&label, &source)
            .map_err(|message| conflict("parse_before", message))?;
        progress
            .claim(operation_index, operation, &file, &label)
            .map_err(|message| conflict("overlap", message))?;
        progress
            .names
            .extend(names_with_a_new_form(operation, &file));

        let tails = progress.tails.entry(path.clone()).or_default();
        let plan =
            plan_operation(operation, &file, tails).map_err(|message| conflict("plan", message))?;
        let updated = apply_text_edits(&source, &plan.edits);
        SourceFile::parse(&label, &updated).map_err(|message| conflict("validate", message))?;
        let (plan, updated) = layout::settle(&source, updated, plan);
        tails.update(&plan);
        if let Some(state) = self.files.get_mut(&path) {
            state.current = updated;
        }
        Ok(describe_edits(&label, &source, plan.edits, operation_index))
    }

    /// The text of a file, and from now on the file is one of the project's.
    fn text(&mut self, path: &Path) -> Result<String, String> {
        if let Some(state) = self.files.get(path) {
            return Ok(state.current.clone());
        }
        let text = fs::read_to_string(path)
            .map_err(|error| format!("cannot read {}: {error}", display_path(path)))?;
        let state = FileState {
            original: Some(text.clone()),
            current: text.clone(),
        };
        self.files.insert(path.to_path_buf(), state);
        Ok(text)
    }

    /// The path of a file of the project, on the disk or not.
    fn existing_file(&self, raw: &str) -> Option<PathBuf> {
        let path = machine_paths::canonical_machine_path_buf(&self.root.join(raw));
        self.has_file(&path).then_some(path)
    }

    fn has_file(&self, path: &Path) -> bool {
        self.files.contains_key(path) || path.exists()
    }

    /// The path of a file that is not there yet.
    fn new_file(&self, raw: &str) -> Result<PathBuf, String> {
        let raw = Path::new(raw);
        if !is_source(raw) {
            let [present, former] = source_files::ENDINGS;
            return Err(format!(
                "create_file requires a `target_file` that ends in `.{present}`, or in `.{former}`"
            ));
        }
        let path = machine_paths::canonical_machine_path_buf(&self.root.join(raw));
        let goes_up = raw.components().any(|part| part == Component::ParentDir);
        if goes_up || !path.starts_with(&self.root) {
            return Err(format!("`{}` is not in the project", raw.display()));
        }
        if self.files.contains_key(&path) || fs::symlink_metadata(&path).is_ok() {
            return Err(format!("the file `{}` exists already", raw.display()));
        }
        let other = with_other_ending(&path).filter(|other| self.has_file(other));
        if let Some(other) = other {
            let other = other.strip_prefix(&self.root).unwrap_or(&other).display();
            let raw = raw.display();
            return Err(format!(
                "`{other}` is there: `{raw}` would be the same file with another ending"
            ));
        }
        let folder = path.ancestors().skip(1).find(|folder| folder.exists());
        if folder.is_some_and(|folder| !folder.is_dir()) || self.is_in_new_file(&path) {
            return Err(format!("the folder of `{}` is a file", raw.display()));
        }
        Ok(path)
    }

    fn is_in_new_file(&self, path: &Path) -> bool {
        let mut folders = path.ancestors().skip(1);
        folders.any(|folder| self.files.contains_key(folder))
    }

    fn target_file(&mut self, operation: &PatchOperation) -> Result<PathBuf, String> {
        let target = operation.target();
        if let Some(raw) = target.file {
            return self.existing_file(raw).ok_or_else(|| {
                let path = self.root.join(raw);
                let other = with_other_ending(Path::new(raw));
                let other = other.filter(|other| self.has_file(&self.root.join(other)));
                let hint =
                    other.map_or(String::new(), |it| format!("; `{}` is there", it.display()));
                format!("target file does not exist: {}{hint}", path.display())
            });
        }
        if let Some(symbol) = target.symbol {
            return self.file_of_symbol(target.kinds, symbol);
        }
        self.default_main_file().ok_or_else(|| {
            let kind = operation.kind();
            let [present, former] = MAIN_FILES;
            format!("{kind} requires `target_file` when `{present}` and `{former}` are missing")
        })
    }

    fn file_of_symbol(&mut self, kinds: &[SymbolKind], name: &str) -> Result<PathBuf, String> {
        if self.symbols.is_none() {
            let symbols = symbol_query::list_symbols(&self.root)
                .map_err(|error| format!("failed to index symbols: {error}"))?;
            self.symbols = Some(symbols);
        }
        let on_disk = self.symbols.iter().flatten();
        let mut found: BTreeSet<PathBuf> = on_disk
            .filter(|symbol| symbol.is_named(kinds, name))
            .map(|symbol| {
                machine_paths::canonical_machine_path_buf(Path::new(&symbol.location.file))
            })
            .filter(|path| !self.files.contains_key(path))
            .collect();
        for (path, state) in &self.files {
            let file = SourceFile::parse("", &state.current);
            let is_there = file.is_ok_and(|file| match kinds {
                [SymbolKind::Function] => file.has_function(name),
                [SymbolKind::Struct] => file.has_struct(name),
                _ => file.has_item(name),
            });
            if is_there {
                found.insert(path.clone());
            }
        }

        let kind = match kinds {
            [kind] => kind.as_str(),
            _ => "symbol",
        };
        let mut paths = found.iter();
        match (paths.next(), paths.next()) {
            (Some(path), None) => Ok(path.clone()),
            (None, _) => Err(format!(
                "unable to resolve {kind} `{name}` in project symbol index"
            )),
            _ => {
                let paths: Vec<_> = found.iter().map(|path| display_path(path)).collect();
                Err(format!(
                    "ambiguous {kind} `{name}` across files: {}",
                    paths.join(", ")
                ))
            }
        }
    }

    /// The main file of the project, which can be missing when no `liyana.toml` names it.
    pub fn main_file(&self) -> anyhow::Result<Option<PathBuf>> {
        let manifest = read_manifest(&self.root).context("failed to read the project manifest")?;
        Ok(match manifest {
            Some(manifest) => {
                let main = manifest.main_file(&self.root, |file| self.has_file(file));
                Some(self.root.join(main))
            }
            None => self.default_main_file(),
        })
    }

    fn default_main_file(&self) -> Option<PathBuf> {
        let mut names = MAIN_FILES.into_iter();
        names.find_map(|name| self.existing_file(name))
    }

    /// Finds the errors that `liyana check` finds for the project with the texts after the last
    /// operation, and those of each changed file that no other program has. Gives the files
    /// that this read. The error has the operation that brought it.
    fn check(
        &self,
        changed: &[PathBuf],
        before: &Sources,
        progress: &Progress,
    ) -> Result<BTreeSet<String>, (usize, String)> {
        let steps = &progress.steps;
        let (Some(after), false) = (steps.last(), changed.is_empty()) else {
            return Ok(BTreeSet::new());
        };
        let broken = |error: anyhow::Error| (0, format!("semantic validation failed: {error:#}"));
        let main = self.main_file().map_err(broken)?;
        let main = main.map(|path| display_path(&path));
        let users = self.other_users(&progress.names, after).map_err(broken)?;
        let changed_files: Vec<String> = changed.iter().map(|path| display_path(path)).collect();
        // The patch is not guilty of an old error in a program that it does not change.
        let is_refused = |check: &Check| {
            let mut errors = check.errors.clone();
            let is_part = Some(&check.program) == main.as_ref();
            if !errors.is_empty() && !is_part && !changed_files.contains(&check.program) {
                let old = check_program(
                    Path::new(&check.program),
                    &mut LoadRequest::single(before),
                    Some(&mut Vec::new()),
                );
                for old in old.errors {
                    let same = errors.iter().position(|error| error.key == old.key);
                    same.map(|index| errors.remove(index));
                }
            }
            errors
        };
        let found = match self
            .search(changed, &users, after, is_refused)
            .map_err(broken)?
        {
            Ok(files) => return Ok(files),
            Err(found) => found,
        };
        let has_error = |sources| {
            let is_there = |check: &Check| {
                let same = |error: &&ProjectError| error.key == found.errors[0].key;
                check.errors.iter().filter(same).cloned().collect()
            };
            matches!(self.search(changed, &users, sources, is_there), Ok(Err(_)))
        };
        let mut since = steps.len() - 1;
        while since > 0 && has_error(&steps[since - 1]) {
            since -= 1;
        }
        let note = match since == 0 && has_error(before) {
            true => " (the project has this error without the patch too)",
            false => "",
        };
        let texts = found.errors.iter().take(3).map(|error| error.text.as_str());
        Err((
            since,
            format!(
                "semantic validation failed for {}: {}{note}",
                found.program,
                texts.collect::<Vec<_>>().join(" | ")
            ),
        ))
    }

    /// The files outside of `src`, such as tests, that have one of `names`. `liyana check` for
    /// the project does not read them, and a new signature can break them.
    fn other_users(
        &self,
        names: &BTreeSet<String>,
        sources: &Sources,
    ) -> anyhow::Result<Vec<PathBuf>> {
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let mut files = Vec::new();
        collect_project_sources(&self.root, &mut files)?;
        let packages = packages_of(&self.root)
            .map_err(|error| anyhow::anyhow!(describe_diagnostic(&error)))?;
        let is_user = |file: &PathBuf| {
            // These fixtures of `liyana test` have errors that they expect. A folder with an
            // own `liyana.toml` is another package.
            let mut folders = file.ancestors().skip(1).filter_map(|it| it.file_name());
            if folders.any(|name| name == "compile-fail" || name == "golden") {
                return false;
            }
            let package = find_manifest_root(file).unwrap_or_else(|| self.root.clone());
            let Some(text) = source_text(sources, &display_path(file)) else {
                return false;
            };
            let mut words = text.split(|c: char| !c.is_alphanumeric() && c != '_');
            packages.contains(&package)
                && words.any(|word| names.contains(word))
                && !is_spec_file(&text)
        };
        files.retain(is_user);
        Ok(files)
    }

    /// Checks the programs of `liyana check`, and then each file of `changed` that none of them
    /// has. Each of `users` only has to pass the type check. Stops at the first program for
    /// which `wanted` gives errors, and otherwise gives the files that the checks read.
    fn search(
        &self,
        changed: &[PathBuf],
        users: &[PathBuf],
        sources: &Sources,
        wanted: impl Fn(&Check) -> Vec<ProjectError>,
    ) -> anyhow::Result<Result<BTreeSet<String>, FoundErrors>> {
        let mut found = None;
        let mut trials = Vec::new();
        let mut files = BTreeSet::new();
        let mut covered = BTreeSet::new();
        let mut request = LoadRequest::new(sources);
        let mut visit = |input: &Path, is_full: bool| {
            if found.is_some() || covered.contains(&display_path(input)) {
                return Ok(BTreeMap::new());
            }
            let text = sources.get(input).filter(|text| is_spec_file(text));
            let check = match text {
                Some(text) => check_spec_file(&self.root, input, text, sources),
                None => check_program(input, &mut request, is_full.then_some(&mut trials)),
            };
            let errors = wanted(&check);
            files.extend(check.files);
            covered.insert(check.program.clone());
            if !errors.is_empty() {
                let program = check.program;
                found = Some(FoundErrors { program, errors });
                return Ok(BTreeMap::new());
            }
            // An error can hide others, so the files of this program get their own check.
            if !check.errors.is_empty() {
                return Ok(BTreeMap::new());
            }
            covered.extend(check.module_files.values().cloned());
            Ok(check.module_files)
        };
        let packages = packages_of(&self.root)
            .map_err(|error| anyhow::anyhow!(describe_diagnostic(&error)))?;
        for package in packages {
            let has_main = || {
                let mut names = MAIN_FILES.iter();
                names.any(|name| is_there(&package.join(name), sources))
            };
            if ProjectFile::Manifest.find(&package).is_some() || has_main() {
                check_package(&package, sources, |input| visit(input, true))?;
            }
        }
        for path in changed {
            visit(path, true)?;
        }
        for path in users {
            visit(path, false)?;
        }
        Ok(match found {
            Some(found) => Err(found),
            None => Ok(files),
        })
    }

    fn writes(&self, edits: &[PatchEdit]) -> Vec<write::FileWrite> {
        let changed = self.files.iter().filter(|(_, state)| {
            let original = state.original.as_ref();
            original != Some(&state.current)
        });
        changed
            .map(|(path, state)| {
                let label = display_path(path);
                let edits = edits.iter().filter(|edit| edit.file == label);
                write::FileWrite {
                    path: path.clone(),
                    original: state.original.clone(),
                    text: state.current.clone(),
                    operation_index: edits.map(|edit| edit.operation_index).max().unwrap_or(0),
                }
            })
            .collect()
    }
}

impl Progress {
    /// Refuses an operation that would undo a change of an earlier one.
    fn claim(
        &mut self,
        operation_index: usize,
        operation: &PatchOperation,
        file: &SourceFile,
        label: &str,
    ) -> Result<(), String> {
        let function_key = |target: &str| {
            let name = file.full_name(target.trim());
            format!("{label}::{name}")
        };
        let item_key = |name: &str| {
            let place = file.place(name).ok().flatten();
            let key = place.map_or(name.trim().to_string(), |it| it.key);
            format!("{label}::{key}")
        };
        let new_key = |anchor: &Option<String>, name: &str| {
            let key = file.key_of_new(anchor.as_deref(), name);
            format!("{label}::{key}")
        };
        // The names of what these add show whether a later operation replaces it.
        if let PatchOperation::AddItem { after_symbol, .. } = operation {
            for (_, name) in operation.new_items().unwrap_or_default() {
                let name = name.rsplit("::").next().unwrap_or(&name);
                (self.changed).insert(new_key(after_symbol, name), operation_index);
            }
        }
        let kind = operation.kind();
        let mut earlier = None;
        let target = match operation {
            PatchOperation::AddFunction {
                after_symbol,
                function,
                ..
            } => new_key(after_symbol, function.name.trim()),
            PatchOperation::AddMatchArm {
                target_function,
                match_index,
                arm_pattern,
                ..
            }
            | PatchOperation::ModifyMatchArm {
                target_function,
                match_index,
                arm_pattern,
                ..
            } => {
                let function = function_key(target_function);
                self.changed_arms.insert(function.clone(), operation_index);
                self.changed.insert(function.clone(), operation_index);
                format!("{function}::{match_index}::{}", normalize_ws(arm_pattern))
            }
            PatchOperation::ReplaceFunctionBody {
                target_function, ..
            } => {
                let function = function_key(target_function);
                earlier = self.changed_arms.get(&function).copied();
                function
            }
            PatchOperation::AddField {
                target_struct,
                field,
                ..
            } => format!("{label}::{}::{}", target_struct.trim(), field.name.trim()),
            PatchOperation::AddDocComment { symbol, .. } => item_key(symbol),
            PatchOperation::ReplaceSignature {
                target_function, ..
            } => function_key(target_function),
            PatchOperation::ReplaceItem { symbol, .. }
            | PatchOperation::RemoveItem {
                symbol: Some(symbol),
                ..
            } => {
                let item = item_key(symbol);
                let part = format!("{item}::");
                let changed = self.changed.iter();
                let parts = changed.filter(|(key, _)| **key == item || key.starts_with(&part));
                earlier = parts.map(|(_, index)| *index).max();
                item
            }
            // Two of these never change the same text.
            PatchOperation::AddItem { .. }
            | PatchOperation::AddImport { .. }
            | PatchOperation::RemoveItem { .. }
            | PatchOperation::CreateFile { .. } => return Ok(()),
        };
        self.changed.insert(target.clone(), operation_index);
        let target = format!("{kind}::{target}");
        let same = self.targets.insert(target.clone(), operation_index);
        match same.or(earlier) {
            Some(previous) => Err(format!(
                "operation overlaps semantic target from operation {previous}: {target}"
            )),
            None => Ok(()),
        }
    }
}

fn plan_operation(
    operation: &PatchOperation,
    file: &SourceFile,
    tails: &Tails,
) -> Result<Plan, String> {
    match operation {
        PatchOperation::AddFunction {
            after_symbol,
            function,
            ..
        } => file.add_function(tails, after_symbol.as_deref().map(str::trim), function),
        PatchOperation::AddItem {
            after_symbol,
            source,
            ..
        } => file.add_item(tails, after_symbol.as_deref().map(str::trim), source),
        PatchOperation::AddImport { module, .. } => file.add_import(module),
        PatchOperation::AddDocComment {
            symbol,
            text,
            replace,
            ..
        } => file.add_doc_comment(symbol.trim(), text, *replace),
        PatchOperation::ReplaceSignature {
            target_function,
            params,
            return_type,
            effects,
            capabilities,
            requires,
            ensures,
            ..
        } => {
            let signature = NewSignature {
                params: params.as_deref(),
                return_type: return_type.as_deref(),
                effects: effects.as_deref(),
                capabilities: capabilities.as_deref(),
                requires: requires.as_deref(),
                ensures: ensures.as_deref(),
            };
            file.replace_signature(target_function.trim(), &signature)
        }
        PatchOperation::ReplaceItem { symbol, source, .. } => {
            file.replace_item(symbol.trim(), source)
        }
        PatchOperation::RemoveItem { symbol, import, .. } => match (symbol, import) {
            (Some(symbol), None) => file.remove_item(symbol.trim()),
            (None, Some(module)) => file.remove_import(module),
            _ => Err("remove_item requires `symbol` or `import`, and not both".to_string()),
        },
        PatchOperation::ReplaceFunctionBody {
            target_function,
            new_body,
            ..
        } => file.replace_function_body(target_function.trim(), new_body),
        PatchOperation::AddMatchArm {
            target_function,
            match_index,
            arm_pattern,
            body,
            after_pattern,
            before_pattern,
            ..
        } => {
            let arm = NewArm {
                pattern: arm_pattern,
                body,
                after: after_pattern.as_deref(),
                before: before_pattern.as_deref(),
            };
            file.add_match_arm(tails, target_function.trim(), *match_index, &arm)
        }
        PatchOperation::ModifyMatchArm {
            target_function,
            match_index,
            arm_pattern,
            new_pattern,
            new_body,
            ..
        } => file.modify_match_arm(
            target_function.trim(),
            *match_index,
            arm_pattern,
            new_pattern.as_deref(),
            new_body.as_deref(),
        ),
        PatchOperation::AddField {
            target_struct,
            field,
            ..
        } => file.add_field(target_struct.trim(), field),
        PatchOperation::CreateFile { .. } => Err("create_file changes no file".to_string()),
    }
}

/// The names of what the operation removes or gives another form.
fn names_with_a_new_form(operation: &PatchOperation, file: &SourceFile) -> BTreeSet<String> {
    match operation {
        PatchOperation::ReplaceSignature {
            target_function: name,
            ..
        } => {
            let name = name.trim();
            BTreeSet::from([name.rsplit("::").next().unwrap_or(name).to_string()])
        }
        PatchOperation::AddField {
            target_struct: name,
            ..
        }
        | PatchOperation::ReplaceItem { symbol: name, .. }
        | PatchOperation::RemoveItem {
            symbol: Some(name), ..
        } => file.names_of(name),
        _ => BTreeSet::new(),
    }
}

/// Checks the program of `input` as `liyana check` does. `trials` has the functions that ran for
/// another program with the same texts, and gets those of this one. Without it, only the
/// frontend checks the program.
fn check_program(
    input: &Path,
    request: &mut LoadRequest<'_>,
    trials: Option<&mut Vec<Trial>>,
) -> Check {
    let mut run = |trials: Option<&Vec<Trial>>| {
        let sources = request.sources;
        let mut front = request.frontend(input, FrontendOptions::default())?;
        let Some(trials) = trials else {
            return Ok((front, None));
        };
        let steps = Steps {
            known: trials,
            ..Steps::default()
        };
        let new = complete_check(&mut front, steps, sources, |_| Vec::new())?;
        anyhow::Ok((front, new))
    };
    let (output, new) = match run(trials.as_deref()) {
        Ok(result) => result,
        Err(error) => {
            let text = format!("{error:#}");
            let key = (text.clone(), String::new());
            return Check {
                program: display_path(input),
                errors: vec![ProjectError { key, text }],
                module_files: BTreeMap::new(),
                files: BTreeSet::new(),
            };
        }
    };
    if let Some(trials) = trials {
        trials.extend(new.into_iter().flatten());
    }
    let packages = output.module_files.iter().filter_map(|(module, file)| {
        let folders = Path::new(file).ancestors().skip(1);
        let mut manifests = folders.filter_map(|folder| ProjectFile::Manifest.find(folder));
        match module.split('.').next() {
            Some("std") => None,
            _ => manifests.next(),
        }
    });
    let mut files: BTreeSet<String> = packages.map(|path| display_path(&path)).collect();
    files.extend(output.module_files.values().cloned());
    files.insert(output.file.clone());
    let errors = output.diagnostics.iter().filter(|diag| diag.is_error());
    Check {
        errors: errors.map(ProjectError::of).collect(),
        program: output.file,
        module_files: output.module_files,
        files,
    }
}

/// Checks a file for `liyana synthesize`, which no program has.
fn check_spec_file(root: &Path, file: &Path, text: &str, sources: &Sources) -> Check {
    let errors = synthesize::spec_errors(root, file, text, sources);
    let errors = errors.unwrap_or_else(|error| vec![format!("{error:#}")]);
    let errors = errors.into_iter().map(|text| ProjectError {
        key: (text.clone(), display_path(file)),
        text,
    });
    Check {
        program: display_path(file),
        errors: errors.collect(),
        module_files: BTreeMap::new(),
        files: BTreeSet::from([display_path(file)]),
    }
}

impl ProjectError {
    fn of(diagnostic: &Diagnostic) -> Self {
        let message = format!("{}: {}", diagnostic.code, diagnostic.message);
        let Some(span) = diagnostic.spans.first() else {
            let key = (message.clone(), String::new());
            return Self { key, text: message };
        };
        let place = match (span.start_line, span.start_column) {
            (Some(line), Some(column)) => format!("{}:{line}:{column}", span.file),
            _ => span.file.clone(),
        };
        Self {
            text: format!("{message} (at {place})"),
            key: (message, span.file.clone()),
        }
    }
}

/// `edits` come in the order of the text and do not overlap.
fn apply_text_edits(source: &str, edits: &[TextEdit]) -> String {
    let mut output = source.to_string();
    for edit in edits.iter().rev() {
        output.replace_range(edit.start..edit.end, &edit.replacement);
    }
    output
}

fn describe_edits(
    file: &str,
    source: &str,
    edits: Vec<TextEdit>,
    operation_index: usize,
) -> (Vec<PatchEdit>, Vec<PatchPreview>) {
    let describe = |edit: TextEdit| {
        let preview = PatchPreview {
            file: file.to_string(),
            start: edit.start,
            end: edit.end,
            before: source[edit.start..edit.end].to_string(),
            after: edit.replacement.clone(),
            message: edit.message.clone(),
            operation_index,
        };
        let edit = PatchEdit {
            file: file.to_string(),
            start: edit.start,
            end: edit.end,
            replacement: edit.replacement,
            message: edit.message,
            operation_index,
        };
        (edit, preview)
    };
    edits.into_iter().map(describe).unzip()
}

fn describe_diagnostic(diagnostic: &Diagnostic) -> String {
    format!("{}: {}", diagnostic.code, diagnostic.message)
}

fn summarize_error_diagnostics(diagnostics: &[Diagnostic]) -> String {
    let errors = diagnostics.iter().filter(|diag| diag.is_error()).take(3);
    let errors: Vec<_> = errors.map(describe_diagnostic).collect();
    errors.join(" | ")
}

fn display_path(path: &Path) -> String {
    machine_paths::canonical_machine_path(path)
}

fn conflict(
    operation_index: usize,
    kind: &str,
    message: String,
    file: Option<&Path>,
) -> PatchConflict {
    PatchConflict {
        operation_index,
        kind: kind.to_string(),
        message,
        file: file.map(display_path),
        stale: None,
    }
}

fn empty_response(mode: PatchMode, is_guarded: bool) -> PatchResponse {
    let version = match is_guarded {
        true => GUARDED_PROTOCOL_VERSION,
        false => PATCH_PROTOCOL_VERSION,
    };
    PatchResponse {
        protocol_version: version.to_string(),
        phase: "patch".to_string(),
        mode: mode.as_str().to_string(),
        ok: false,
        files_changed: Vec::new(),
        applied_edits: Vec::new(),
        conflicts: Vec::new(),
        previews: Vec::new(),
        receipt: None,
    }
}

pub fn format_patch_response_text(response: &PatchResponse) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "patch {}: ok={} files_changed={} edits={} conflicts={}",
        response.mode,
        response.ok,
        response.files_changed.len(),
        response.applied_edits.len(),
        response.conflicts.len()
    ));

    for file in &response.files_changed {
        lines.push(format!("  changed {file}"));
    }

    for preview in &response.previews {
        lines.push(format!(
            "  edit#{} {}:{}..{} {}",
            preview.operation_index, preview.file, preview.start, preview.end, preview.message
        ));
        if !preview.before.is_empty() {
            lines.push(format!("    - {}", preview.before.replace('\n', "\\n")));
        }
        lines.push(format!("    + {}", preview.after.replace('\n', "\\n")));
    }

    if let Some(receipt) = &response.receipt {
        let count = receipt.files.len();
        lines.push(format!("  receipt for {count} files, see `--json`"));
    }

    for conflict in &response.conflicts {
        let file = conflict
            .file
            .as_ref()
            .map(|value| format!(" ({value})"))
            .unwrap_or_default();
        lines.push(format!(
            "  conflict#{} [{}] {}{}",
            conflict.operation_index, conflict.kind, conflict.message, file
        ));
    }

    lines.join("\n")
}

#[cfg(test)]
mod tests;
