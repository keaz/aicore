mod activity;
mod client;
mod groups;
mod impact;
mod journal;
mod leases;
mod plan;
mod preview;
mod publish;
pub use client::{execute, json_failure, LockAction, SessionAction, SessionReply};
use client::{IndexStatus, Problem, SessionIndex};
pub use publish::ReceiptSource;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::cli_contract::CLI_CONTRACT_VERSION;
use crate::diagnostics::Diagnostic;
use crate::driver::{has_errors, run_frontend_with_sources, FrontendOptions};
use crate::machine_paths;
use crate::patch_protocol::{self, PatchDocument, PatchOperation, PatchedProject};
use crate::project_files::{folder_of_user, SESSIONS};
use crate::source_files::{main_file, with_former_ending};
use crate::symbol_query::{self, SymbolKind, SymbolRecord};
use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};

const SESSION_SCHEMA_VERSION: u32 = 5;
const SESSION_PHASE: &str = "session";
const STATE_FILE_NAME: &str = "state.json";
const STATE_LOCK_NAME: &str = ".state.lock";
const STATE_LOCK_SCHEMA_VERSION: u32 = 1;
const LOCK_WAIT_RETRIES: usize = 200;
const LOCK_WAIT_INTERVAL_MS: u64 = 5;
const DEFAULT_STALE_LOCK_TTL_MS: u64 = 120_000;
const DEFAULT_LEASE_MS: u64 = 30_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionSummary {
    #[serde(skip)]
    pub closed_ms: Option<u64>,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub created_ms: u64,
    pub active_locks: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionSymbol {
    pub key: String,
    pub kind: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span_start: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span_end: Option<usize>,
    #[serde(default)]
    pub synthetic: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionLockView {
    #[serde(skip)]
    pub handle: String,
    #[serde(skip)]
    pub generation: u64,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    pub acquired_ms: u64,
    pub expires_ms: u64,
    #[serde(default)]
    pub expired: bool,
    pub target: SessionSymbol,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SessionCreateResponse {
    pub protocol_version: String,
    pub phase: String,
    pub command: String,
    pub session: SessionSummary,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SessionListResponse {
    pub protocol_version: String,
    pub phase: String,
    pub command: String,
    pub sessions: Vec<SessionSummary>,
    pub locks: Vec<SessionLockView>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SessionLockResponse {
    pub protocol_version: String,
    pub phase: String,
    pub command: String,
    pub action: String,
    pub ok: bool,
    pub session_id: String,
    pub target: SessionSymbol,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock: Option<SessionLockView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub denied_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reclaimed_from: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SessionOperationSummary {
    #[serde(skip)]
    dependencies: Vec<plan::OperationKey>,
    #[serde(skip)]
    fingerprint: String,
    pub session_id: String,
    pub operation_id: String,
    pub patch: String,
    pub symbols: Vec<SessionSymbol>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SessionConflictEntry {
    // Only the negotiated wire representation includes the detailed cause.
    #[serde(skip)]
    cause: Option<Problem>,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<SessionSymbol>,
    pub sessions: Vec<String>,
    pub operation_ids: Vec<String>,
    pub patches: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SessionConflictResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlap_only: Option<bool>,
    pub protocol_version: String,
    pub phase: String,
    pub command: String,
    pub plan: String,
    pub ok: bool,
    pub operations: Vec<SessionOperationSummary>,
    pub conflicts: Vec<SessionConflictEntry>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SessionMergeResponse {
    pub protocol_version: String,
    pub phase: String,
    pub command: String,
    pub plan: String,
    pub ok: bool,
    pub valid: bool,
    pub entry: String,
    pub merged_files: Vec<String>,
    pub operations: Vec<SessionOperationSummary>,
    pub conflicts: Vec<SessionConflictEntry>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
struct SessionState {
    #[serde(default)]
    history: std::collections::VecDeque<activity::Event>,
    #[serde(default)]
    completed: BTreeMap<String, publish::Published>,
    #[serde(default = "default_session_schema_version")]
    schema_version: u32,
    #[serde(default = "default_next_session_seq")]
    next_session_seq: u64,
    #[serde(default)]
    next_generation: u64,
    sessions: Vec<StoredSession>,
    locks: Vec<StoredLock>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
struct StoredSession {
    #[serde(default)]
    closed_ms: Option<u64>,
    id: String,
    label: Option<String>,
    created_ms: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
struct StoredLock {
    #[serde(default)]
    handle: String,
    #[serde(default)]
    generation: u64,
    #[serde(default)]
    requires_handle: bool,
    session_id: String,
    operation_id: Option<String>,
    acquired_ms: u64,
    expires_ms: u64,
    target: SessionSymbol,
}

#[derive(Debug, Clone)]
struct TargetSelector {
    kind: Option<SymbolKind>,
    name: String,
    module: Option<String>,
}

#[derive(Debug, Clone)]
struct PlannedOperation {
    ordinal: usize,
    dependencies: Vec<plan::OperationKey>,
    fingerprint: String,
    session_id: String,
    operation_id: String,
    patch_display: String,
    document: PatchDocument,
    symbols: Vec<SessionSymbol>,
}

#[derive(Debug)]
struct StateLockGuard {
    path: PathBuf,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct StateLockMetadata {
    schema_version: u32,
    pid: u32,
    host: String,
    created_ms: u64,
    process_hint: String,
}

#[derive(Debug, Clone)]
struct LockObservation {
    summary: String,
}

impl StateLockMetadata {
    fn current() -> Self {
        let pid = std::process::id();
        let host = current_host_identifier();
        let created_ms = current_time_ms();
        Self {
            schema_version: STATE_LOCK_SCHEMA_VERSION,
            pid,
            host: host.clone(),
            created_ms,
            process_hint: format!("pid={pid}@{host}"),
        }
    }
}

impl Drop for StateLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Resolve once, before reading state or resolving a patch, for *both* transports.
/// The path of the plan itself is still relative to the client's working directory.
pub(crate) fn session_root(input: &Path) -> anyhow::Result<PathBuf> {
    use crate::project_root::{find_manifest_root, project_dir};
    let input = project_dir(input);
    let canonical = fs::canonicalize(input).map_err(|error| {
        Problem::new(
            "project_unavailable",
            format!("cannot open session project {}: {error}", input.display()),
            "inspect_project",
            json!({"project": input}),
        )
    })?;
    let manifest = find_manifest_root(input);
    let root = if let Some(root) = &manifest {
        fs::canonicalize(project_dir(root))?
    } else {
        let dir = if canonical.is_dir() {
            canonical.as_path()
        } else {
            canonical.parent().context("missing source directory")?
        };
        // Convention for a loose project with the same src/ layout as a package.
        dir.ancestors()
            .find(|dir| dir.file_name().is_some_and(|name| name == "src"))
            .and_then(Path::parent)
            .unwrap_or(dir)
            .to_owned()
    };
    // An older daemon accepted any subdirectory. The name change can
    // also leave a registry shadowed by a new folder at the package root.
    // Never give another client ownership through the selected registry
    // when a second one has live state or an interrupted publication.
    let registry = sessions_root(&root);
    let mut dirs = vec![root.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            if SESSIONS.iter().any(|folder| name == *folder) {
                if path != registry
                    && (path.join(STATE_FILE_NAME).try_exists()? || journal::pending_in(&path)?)
                {
                    return Err(Problem::new(
                        "divergent_registry",
                        format!(
                            "divergent session registry at {}. Stop all writers, back up both registries, \
                             reconcile work and archive the extra registry before reacquiring leases at {}",
                            path.display(), registry.display()
                        ),
                        "reconcile_registries",
                        json!({"registry":registry, "other":path}),
                    ).into());
                }
                continue;
            }
            if !entry.file_type()?.is_dir()
                || crate::package_workflow::is_hidden(&path)
                || !crate::package_workflow::is_part_of_package(&path)
                || crate::project_root::has_manifest(&path)
                || (manifest.is_none() && dir == root && name != "src")
            {
                continue;
            }
            dirs.push(path);
        }
    }
    Ok(root)
}

pub fn default_lease_ms() -> u64 {
    DEFAULT_LEASE_MS
}

pub fn create_session(
    project_root: &Path,
    label: Option<&str>,
    now_ms: Option<u64>,
) -> anyhow::Result<SessionCreateResponse> {
    let project_root = session_root(project_root)?;
    let label = label.map(str::trim).filter(|value| !value.is_empty());
    let now_ms = now_ms.unwrap_or_else(current_time_ms);
    with_state_mut(&project_root, Some(now_ms), |state| {
        let id = format!("sess-{:04}", state.next_session_seq);
        state.next_session_seq = state
            .next_session_seq
            .checked_add(1)
            .context("session sequence exhausted")?;
        state.sessions.push(StoredSession {
            closed_ms: None,
            id: id.clone(),
            label: label.map(ToString::to_string),
            created_ms: now_ms,
        });
        state.sessions.sort_by(|lhs, rhs| lhs.id.cmp(&rhs.id));

        Ok(SessionCreateResponse {
            protocol_version: CLI_CONTRACT_VERSION.to_string(),
            phase: SESSION_PHASE.to_string(),
            command: "create".to_string(),
            session: SessionSummary {
                closed_ms: None,
                id,
                label: label.map(ToString::to_string),
                created_ms: now_ms,
                active_locks: 0,
            },
        })
    })
}

pub fn list_sessions(
    project_root: &Path,
    now_ms: Option<u64>,
) -> anyhow::Result<SessionListResponse> {
    let project_root = session_root(project_root)?;
    let _reader = crate::project_root::session_reader(&project_root)?;
    let mut state = load_state(&project_root)?;
    if !state.locks.is_empty() {
        let locations = session_symbols(&project_root)?
            .iter()
            .map(|symbol| symbol_to_session_symbol(&project_root, symbol))
            .map(|target| (target.key.clone(), target))
            .collect::<BTreeMap<_, _>>();
        for lock in &mut state.locks {
            if let Some(target) = locations.get(&lock.target.key) {
                lock.target = target.clone();
            }
        }
    }
    let now_ms = now_ms.unwrap_or_else(current_time_ms);
    let sessions = state
        .sessions
        .iter()
        .map(|session| SessionSummary {
            closed_ms: session.closed_ms,
            id: session.id.clone(),
            label: session.label.clone(),
            created_ms: session.created_ms,
            active_locks: state
                .locks
                .iter()
                .filter(|lock| lock.session_id == session.id && !lock_is_expired(lock, now_ms))
                .count(),
        })
        .collect::<Vec<_>>();
    let mut locks = state
        .locks
        .iter()
        .map(|lock| lock_view(lock, now_ms))
        .collect::<Vec<_>>();
    locks.sort_by(|lhs, rhs| {
        lhs.target
            .key
            .cmp(&rhs.target.key)
            .then(lhs.session_id.cmp(&rhs.session_id))
            .then(lhs.operation_id.cmp(&rhs.operation_id))
    });
    Ok(SessionListResponse {
        protocol_version: CLI_CONTRACT_VERSION.to_string(),
        phase: SESSION_PHASE.to_string(),
        command: "list".to_string(),
        sessions,
        locks,
    })
}

pub fn acquire_lock(
    project_root: &Path,
    session_id: &str,
    target_tokens: &[String],
    lease_ms: u64,
    operation_id: Option<&str>,
    now_ms: Option<u64>,
) -> anyhow::Result<SessionLockResponse> {
    Ok(acquire_indexed(
        project_root,
        session_id,
        target_tokens,
        lease_ms,
        operation_id,
        now_ms,
        false,
        false,
    )?
    .0)
}

fn acquire_indexed(
    project_root: &Path,
    session_id: &str,
    target_tokens: &[String],
    lease_ms: u64,
    operation_id: Option<&str>,
    now_ms: Option<u64>,
    strict: bool,
    requires_handle: bool,
) -> anyhow::Result<(SessionLockResponse, IndexStatus)> {
    let project_root = session_root(project_root)?;
    let session_id = session_id.trim();
    if session_id.is_empty() {
        bail!("session id must not be empty");
    }

    let selector = parse_target_selector(target_tokens)?;
    let operation_id = operation_id
        .map(str::trim)
        .filter(|value| !value.is_empty());
    with_state_mut(&project_root, now_ms, |state| {
        ensure_session_exists(state, session_id)?;
        let index = SessionIndex::read(&project_root, strict)?;
        let target = select_cli_target(&project_root, &index.symbols, &selector)?;
        let now_ms = now_ms.unwrap_or_else(current_time_ms);
        let grant = grant_lock(
            state,
            session_id,
            target,
            lease_ms,
            operation_id,
            now_ms,
            requires_handle,
        )?;
        Ok((grant, index.status))
    })
}

fn grant_lock(
    state: &mut SessionState,
    session_id: &str,
    target: SessionSymbol,
    lease_ms: u64,
    operation_id: Option<&str>,
    now_ms: u64,
    requires_handle: bool,
) -> anyhow::Result<SessionLockResponse> {
    let expires_ms = leases::expiry(now_ms, lease_ms)?;
    let mut reclaimed_from = None;
    if let Some(index) = state
        .locks
        .iter()
        .position(|lock| lock.target.key == target.key)
    {
        let existing = &state.locks[index];
        if !lock_is_expired(existing, now_ms) && existing.session_id != session_id {
            return Ok(SessionLockResponse {
                protocol_version: CLI_CONTRACT_VERSION.to_string(),
                phase: SESSION_PHASE.to_string(),
                command: "lock".to_string(),
                action: "acquire".to_string(),
                ok: false,
                session_id: session_id.to_string(),
                target: target.clone(),
                lock: Some(lock_view(existing, now_ms)),
                denied_by: Some(existing.session_id.clone()),
                reclaimed_from: None,
                message: format!(
                    "lock denied: {} is already held by {} until {}",
                    target.key, existing.session_id, existing.expires_ms
                ),
            });
        }
        if !lock_is_expired(existing, now_ms) && (existing.requires_handle || requires_handle) {
            // Once a client opts in, even a delayed legacy release cannot
            // surrender the grant. Re-observing it never extends its lifetime.
            if !requires_handle {
                return Err(Problem::new(
                    "generation_required",
                    "this grant requires explicit renewal with its generation",
                    "list_leases",
                    json!({"session_id":session_id}),
                )
                .into());
            }
            let existing = &mut state.locks[index];
            existing.requires_handle = true;
            return Ok(SessionLockResponse {
                protocol_version: client::EXTENDED.into(),
                phase: SESSION_PHASE.into(),
                command: "lock".into(),
                action: "acquire".into(),
                ok: true,
                session_id: session_id.into(),
                target,
                lock: Some(lock_view(existing, now_ms)),
                denied_by: None,
                reclaimed_from: None,
                message: "already held. Use the handle and generation to renew".into(),
            });
        }
        if existing.session_id != session_id {
            reclaimed_from = Some(existing.session_id.clone());
        }
        state.locks.remove(index);
    }

    let generation = state.issue_generation()?;
    let stored = StoredLock {
        generation,
        handle: leases::handle(generation),
        requires_handle,
        session_id: session_id.to_string(),
        operation_id: operation_id.map(ToString::to_string),
        acquired_ms: now_ms,
        expires_ms,
        target: target.clone(),
    };
    state.locks.push(stored.clone());
    sort_locks(&mut state.locks);

    Ok(SessionLockResponse {
        protocol_version: CLI_CONTRACT_VERSION.to_string(),
        phase: SESSION_PHASE.to_string(),
        command: "lock".to_string(),
        action: "acquire".to_string(),
        ok: true,
        session_id: session_id.to_string(),
        target,
        lock: Some(lock_view(&stored, now_ms)),
        denied_by: None,
        reclaimed_from: reclaimed_from.clone(),
        message: if let Some(previous) = &reclaimed_from {
            format!("lock acquired after reclaiming expired lease from {previous}")
        } else {
            "lock acquired".to_string()
        },
    })
}

pub fn release_lock(
    project_root: &Path,
    session_id: &str,
    target_tokens: &[String],
    now_ms: Option<u64>,
) -> anyhow::Result<SessionLockResponse> {
    let project_root = session_root(project_root)?;
    let session_id = session_id.trim();
    if session_id.is_empty() {
        bail!("session id must not be empty");
    }

    with_state_mut(&project_root, now_ms, |state| {
        ensure_session_exists(state, session_id)?;
        let target = resolve_cli_target(&project_root, target_tokens)?;
        let now_ms = now_ms.unwrap_or_else(current_time_ms);
        let Some(index) = state
            .locks
            .iter()
            .position(|lock| lock.target.key == target.key)
        else {
            return Ok(SessionLockResponse {
                protocol_version: CLI_CONTRACT_VERSION.to_string(),
                phase: SESSION_PHASE.to_string(),
                command: "lock".to_string(),
                action: "release".to_string(),
                ok: false,
                session_id: session_id.to_string(),
                target: target.clone(),
                lock: None,
                denied_by: None,
                reclaimed_from: None,
                message: format!("no lock is recorded for {}", target.key),
            });
        };

        let existing = &state.locks[index];
        if existing.session_id != session_id {
            return Ok(SessionLockResponse {
                protocol_version: CLI_CONTRACT_VERSION.to_string(),
                phase: SESSION_PHASE.to_string(),
                command: "lock".to_string(),
                action: "release".to_string(),
                ok: false,
                session_id: session_id.to_string(),
                target: target.clone(),
                lock: Some(lock_view(existing, now_ms)),
                denied_by: Some(existing.session_id.clone()),
                reclaimed_from: None,
                message: format!(
                    "lock release denied: {} is owned by {}",
                    target.key, existing.session_id
                ),
            });
        }

        if existing.requires_handle {
            return Err(Problem::new(
                "generation_required",
                "release this grant with its handle and generation",
                "list_leases",
                json!({"session_id":session_id}),
            )
            .into());
        }
        let released = state.locks.remove(index);
        Ok(SessionLockResponse {
            protocol_version: CLI_CONTRACT_VERSION.to_string(),
            phase: SESSION_PHASE.to_string(),
            command: "lock".to_string(),
            action: "release".to_string(),
            ok: true,
            session_id: session_id.to_string(),
            target,
            lock: Some(lock_view(&released, now_ms)),
            denied_by: None,
            reclaimed_from: None,
            message: "lock released".to_string(),
        })
    })
}

pub fn detect_conflicts(
    project_root: &Path,
    plan_path: &Path,
) -> anyhow::Result<SessionConflictResponse> {
    check_plan(project_root, plan_path, false, None)
}

pub fn check_plan(
    project_root: &Path,
    plan_path: &Path,
    overlap_only: bool,
    now_ms: Option<u64>,
) -> anyhow::Result<SessionConflictResponse> {
    let project_root = session_root(project_root)?;
    let _reader = crate::project_root::session_reader(&project_root)?;
    let symbols = session_symbols(&project_root)?;
    let plan = analyze_plan(&project_root, plan_path, !overlap_only, now_ms, &symbols)?;
    Ok(conflict_report(plan_path, overlap_only, plan))
}

fn conflict_report(
    plan_path: &Path,
    overlap_only: bool,
    plan: PlanAnalysis,
) -> SessionConflictResponse {
    SessionConflictResponse {
        overlap_only: overlap_only.then_some(true),
        protocol_version: if overlap_only {
            "1.2"
        } else {
            CLI_CONTRACT_VERSION
        }
        .to_owned(),
        phase: SESSION_PHASE.to_string(),
        command: "conflicts".to_string(),
        plan: display_path(plan_path),
        ok: plan.conflicts.is_empty(),
        operations: summarize_operations(&plan.operations),
        conflicts: plan.conflicts,
    }
}

pub fn validate_merge(
    project_root: &Path,
    plan_path: &Path,
    offline: bool,
    now_ms: Option<u64>,
) -> anyhow::Result<SessionMergeResponse> {
    let project_root = session_root(project_root)?;
    let _reader = crate::project_root::session_reader(&project_root)?;
    let symbols = session_symbols(&project_root)?;
    let plan = analyze_plan(&project_root, plan_path, true, now_ms, &symbols)?;
    merge_report(&project_root, plan_path, offline, plan)
}

fn merge_report(
    project_root: &Path,
    plan_path: &Path,
    offline: bool,
    plan: PlanAnalysis,
) -> anyhow::Result<SessionMergeResponse> {
    Ok(validate_overlay(project_root, plan_path, offline, &plan, false)?.report)
}

#[derive(Debug, Serialize)]
struct ReviewedEdit {
    key: plan::OperationKey,
    #[serde(flatten)]
    edit: patch_protocol::PatchPreview,
}

struct Overlay {
    changes: Vec<impact::Change>,
    report: SessionMergeResponse,
    project: PatchedProject,
    edits: Vec<ReviewedEdit>,
    checked: BTreeSet<PathBuf>,
}

/// Every document is checked on the accumulated texts. A failed document is
/// rolled back by PatchedProject. The final program is checked independently.
fn validate_overlay(
    root: &Path,
    path: &Path,
    offline: bool,
    plan: &PlanAnalysis,
    inspect: bool,
) -> anyhow::Result<Overlay> {
    let mut overlay = Overlay {
        changes: Vec::new(),
        report: SessionMergeResponse {
            protocol_version: CLI_CONTRACT_VERSION.to_string(),
            phase: SESSION_PHASE.to_string(),
            command: "merge".into(),
            plan: display_path(path),
            ok: false,
            valid: false,
            entry: String::new(),
            merged_files: Vec::new(),
            operations: summarize_operations(&plan.operations),
            conflicts: plan.conflicts.clone(),
            diagnostics: Vec::new(),
        },
        project: PatchedProject::new(root),
        edits: Vec::new(),
        checked: BTreeSet::new(),
    };
    if !plan.conflicts.is_empty() {
        return Ok(overlay);
    }
    let mut files = BTreeSet::new();
    for op in &plan.operations {
        let mut changed = Vec::new();
        let response = overlay
            .project
            .apply_with_changes(&op.document, inspect.then_some(&mut changed));
        for delta in changed {
            overlay.changes.extend(impact::compare(root, op, delta));
        }
        for mut edit in response.previews {
            edit.file = relativize_path(root, Path::new(&edit.file));
            overlay.edits.push(ReviewedEdit {
                key: op.key(),
                edit,
            });
        }
        for cause in response.conflicts {
            let mut entry = plan::conflict(&op.key(), &op.patch_display, Problem::patch(&cause));
            entry.kind = "patch_conflict".into();
            entry.symbol = op.symbols.first().cloned();
            overlay.report.conflicts.push(entry);
        }
        for file in response.files_changed {
            files.insert(relativize_path(root, Path::new(&file)));
        }
    }
    overlay.report.merged_files = files.into_iter().collect();
    overlay.checked.extend(overlay.project.checked_paths());
    if overlay.report.conflicts.is_empty() {
        let entry = overlay.project.main_file()?.with_context(|| {
            format!(
                "unable to resolve merge entrypoint under {}",
                root.display()
            )
        })?;
        let output = run_frontend_with_sources(
            &entry,
            FrontendOptions { offline },
            &overlay.project.sources(),
        )?;
        overlay.checked.insert(PathBuf::from(output.file));
        overlay
            .checked
            .extend(output.module_files.values().map(PathBuf::from));
        overlay.report.entry = relativize_path(root, &entry);
        overlay.report.diagnostics = output.diagnostics;
        overlay.report.valid = !has_errors(&overlay.report.diagnostics);
        overlay.report.ok = overlay.report.valid;
    }
    Ok(overlay)
}

pub fn format_create_text(response: &SessionCreateResponse) -> String {
    let mut lines = Vec::new();
    lines.push(format!("session create: {}", response.session.id));
    if let Some(label) = &response.session.label {
        lines.push(format!("label: {label}"));
    }
    lines.push(format!("created_ms: {}", response.session.created_ms));
    lines.join("\n")
}

pub fn format_list_text(response: &SessionListResponse) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "session list: {} session(s)",
        response.sessions.len()
    ));
    for session in &response.sessions {
        let mut line = format!("  {}", session.id);
        if let Some(label) = &session.label {
            line.push_str(&format!(" ({label})"));
        }
        line.push_str(&format!(
            " locks={} created_ms={}",
            session.active_locks, session.created_ms
        ));
        lines.push(line);
    }
    if response.locks.is_empty() {
        lines.push("locks: none".to_string());
    } else {
        lines.push(format!("locks ({}):", response.locks.len()));
        for lock in &response.locks {
            lines.push(format!(
                "  {} -> {} expires={}{}",
                lock.target.key,
                lock.session_id,
                lock.expires_ms,
                if lock.expired { " [expired]" } else { "" }
            ));
        }
    }
    lines.join("\n")
}

pub fn format_lock_text(response: &SessionLockResponse) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "session lock {}: {}",
        response.action,
        if response.ok { "ok" } else { "denied" }
    ));
    lines.push(format!("session: {}", response.session_id));
    lines.push(format!("target: {}", response.target.key));
    lines.push(format!("message: {}", response.message));
    if let Some(lock) = &response.lock {
        lines.push(format!(
            "lease: owner={} acquired={} expires={}{}",
            lock.session_id,
            lock.acquired_ms,
            lock.expires_ms,
            if lock.expired { " [expired]" } else { "" }
        ));
    }
    lines.join("\n")
}

pub fn format_conflicts_text(response: &SessionConflictResponse) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "session conflicts: {}",
        if response.ok { "none" } else { "detected" }
    ));
    if response.overlap_only == Some(true) {
        lines.push("overlap only (ownership unchecked, cannot authorize apply)".into());
    }
    lines.push(format!("operations: {}", response.operations.len()));
    if response.conflicts.is_empty() {
        lines.push("conflicts: none".to_string());
    } else {
        lines.push(format!("conflicts ({}):", response.conflicts.len()));
        for conflict in &response.conflicts {
            let symbol = conflict
                .symbol
                .as_ref()
                .map(|symbol| symbol.key.as_str())
                .unwrap_or("<none>");
            lines.push(format!(
                "  [{}] {} sessions={} ops={}",
                conflict.kind,
                symbol,
                conflict.sessions.join(","),
                conflict.operation_ids.join(",")
            ));
        }
    }
    lines.join("\n")
}

pub fn format_merge_text(response: &SessionMergeResponse) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "session merge: {}",
        if response.valid { "valid" } else { "rejected" }
    ));
    if !response.entry.is_empty() {
        lines.push(format!("entry: {}", response.entry));
    }
    if !response.merged_files.is_empty() {
        lines.push(format!("files: {}", response.merged_files.join(", ")));
    }
    if !response.conflicts.is_empty() {
        lines.push(format!("conflicts: {}", response.conflicts.len()));
    }
    if !response.diagnostics.is_empty() {
        lines.push(format!("diagnostics: {}", response.diagnostics.len()));
    }
    lines.join("\n")
}

#[derive(Debug, Clone)]
struct PlanAnalysis {
    context_revision: Option<String>,
    operations: Vec<PlannedOperation>,
    conflicts: Vec<SessionConflictEntry>,
}

fn analyze_plan(
    project_root: &Path,
    plan_path: &Path,
    enforce_locks: bool,
    now_ms: Option<u64>,
    symbols: &[SymbolRecord],
) -> anyhow::Result<PlanAnalysis> {
    let state = load_state(project_root)?;

    let plan = plan::normalize(project_root, plan_path)?;
    preview::check_context(project_root, &plan)?;
    Ok(check_ordered(
        project_root,
        plan,
        &state,
        enforce_locks,
        now_ms,
        symbols,
    ))
}

fn check_ordered(
    project_root: &Path,
    mut plan: PlanAnalysis,
    state: &SessionState,
    enforce_locks: bool,
    now_ms: Option<u64>,
    symbols: &[SymbolRecord],
) -> PlanAnalysis {
    if !plan.conflicts.is_empty() {
        return plan;
    }
    let conflicts = &mut plan.conflicts;
    for operation in &mut plan.operations {
        let key = operation.key();
        let patch = &operation.patch_display;
        if let Err(cause) = ensure_session_exists(state, &key.session_id) {
            conflicts.push(plan::conflict(&key, patch, cause));
            continue;
        }
        let stale = patch_protocol::check_receipt(project_root, &operation.document);
        if !stale.is_empty() {
            conflicts.extend(
                stale
                    .iter()
                    .map(|c| plan::conflict(&key, patch, Problem::patch(c))),
            );
            continue;
        }
        match touched_symbols_for_document(project_root, symbols, &operation.document) {
            Ok(touched) => operation.symbols = touched,
            Err(cause) => {
                let mut entry = plan::conflict(&key, patch, cause);
                entry.kind = "symbol_resolution".into();
                conflicts.push(entry);
            }
        }
    }
    let operations = &plan.operations;
    let mut by_symbol = BTreeMap::new();
    for operation in operations {
        for symbol in &operation.symbols {
            // Two new files cannot use different source endings for the same
            // path. Compare their identities but report the literal target
            // that the first operation requested, as the patch validator does.
            let key = if symbol.synthetic && symbol.kind == "file" {
                format!("pending:file:{}", identity_path(&symbol.name).display())
            } else {
                symbol.key.clone()
            };
            let (_, edits) = by_symbol
                .entry(key)
                .or_insert_with(|| (symbol, Vec::<&PlannedOperation>::new()));
            if edits
                .last()
                .is_none_or(|prev| prev.ordinal != operation.ordinal)
            {
                edits.push(operation);
            }
        }
    }

    for (symbol, operations_for_symbol) in by_symbol.into_values() {
        let symbol_key = &symbol.key;
        let distinct_sessions = operations_for_symbol
            .iter()
            .map(|operation| operation.session_id.clone())
            .collect::<BTreeSet<_>>();
        let same_owner = distinct_sessions.len() == 1;
        if operations_for_symbol.len() < 2
            || (same_owner && plan::sequenced(operations, &operations_for_symbol))
        {
            continue;
        }
        conflicts.push(SessionConflictEntry {
            cause: same_owner.then(|| Problem::new("sequence_required",
                "edits by the same session require an explicit dependency","order_edits",
                json!({"entries":operations_for_symbol.iter().map(|op|op.ordinal).collect::<Vec<_>>()}))),
            kind: if same_owner {"sequence_required"} else {"symbol_overlap"}.to_string(),
            symbol: Some(symbol.clone()),
            sessions: operations_for_symbol
                .iter()
                .map(|operation| operation.session_id.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            operation_ids: operations_for_symbol
                .iter()
                .map(|operation| operation.operation_id.clone())
                .collect(),
            patches: operations_for_symbol
                .iter()
                .map(|operation| operation.patch_display.clone())
                .collect(),
            message: if same_owner {
                format!("order edits to {symbol_key} with depends_on")
            } else {format!("multiple sessions modify the same symbol {}", symbol_key)},
        });
    }

    if enforce_locks {
        let now_ms = now_ms.unwrap_or_else(current_time_ms);
        for operation in operations {
            for symbol in &operation.symbols {
                if symbol.synthetic {
                    continue;
                }
                let maybe_lock = state
                    .locks
                    .iter()
                    .find(|lock| lock.target.key == symbol.key);
                match maybe_lock {
                    Some(lock) if lock_is_expired(lock, now_ms) => {
                        conflicts.push(SessionConflictEntry {
                            cause: Some(Problem::new(
                                "lock_expired",
                                format!(
                                    "{} held by {} until {}",
                                    symbol.name, lock.session_id, lock.expires_ms
                                ),
                                "reacquire",
                                json!({"owner": lock.session_id, "expires_ms":lock.expires_ms}),
                            )),
                            kind: "lock_expired".to_string(),
                            symbol: Some(symbol.clone()),
                            sessions: vec![operation.session_id.clone(), lock.session_id.clone()],
                            operation_ids: vec![operation.operation_id.clone()],
                            patches: vec![operation.patch_display.clone()],
                            message: format!(
                                "lease on {} expired at {}. Acquire again before review",
                                symbol.key, lock.expires_ms
                            ),
                        })
                    }
                    Some(lock) if lock.session_id == operation.session_id => {}
                    Some(lock) => conflicts.push(SessionConflictEntry {
                        cause: Some(Problem::new(
                            "lock_ownership",
                            format!(
                                "{} held by {} until {}",
                                symbol.name, lock.session_id, lock.expires_ms
                            ),
                            "wait",
                            json!({"owner": lock.session_id, "expires_ms":lock.expires_ms}),
                        )),
                        kind: "lock_ownership".to_string(),
                        symbol: Some(symbol.clone()),
                        sessions: vec![operation.session_id.clone(), lock.session_id.clone()],
                        operation_ids: vec![operation.operation_id.clone()],
                        patches: vec![operation.patch_display.clone()],
                        message: format!(
                            "session `{}` cannot merge changes for {} while lock is owned by `{}`",
                            operation.session_id, symbol.key, lock.session_id
                        ),
                    }),
                    None => conflicts.push(SessionConflictEntry {
                        cause: None,
                        kind: "lock_missing".to_string(),
                        symbol: Some(symbol.clone()),
                        sessions: vec![operation.session_id.clone()],
                        operation_ids: vec![operation.operation_id.clone()],
                        patches: vec![operation.patch_display.clone()],
                        message: format!(
                            "session `{}` does not hold an active lock for {}",
                            operation.session_id, symbol.key
                        ),
                    }),
                }
            }
        }
    }

    conflicts.sort_by(|lhs, rhs| {
        lhs.kind
            .cmp(&rhs.kind)
            .then(lhs.sessions.cmp(&rhs.sessions))
            .then(lhs.operation_ids.cmp(&rhs.operation_ids))
            .then(
                lhs.symbol
                    .as_ref()
                    .map(|symbol| &symbol.key)
                    .cmp(&rhs.symbol.as_ref().map(|symbol| &symbol.key)),
            )
    });

    plan
}

fn touched_symbols_for_document(
    project_root: &Path,
    symbols: &[SymbolRecord],
    document: &PatchDocument,
) -> Result<Vec<SessionSymbol>, Problem> {
    let mut touched = Vec::<SessionSymbol>::new();
    // The items that earlier operations of the document add.
    let mut added = Vec::<SessionSymbol>::new();
    for operation in &document.operations {
        let target = operation.target();
        if let Some(path) = target.file {
            preview::validate_path(project_root, &project_root.join(path))?;
        }
        let file = (target.file).map(|raw| relativize_path(project_root, &project_root.join(raw)));
        let is_new = matches!(
            operation,
            PatchOperation::AddFunction { .. } | PatchOperation::AddItem { .. }
        );
        let is_in_block = is_new && target.symbol.is_some_and(|name| name.contains("::"));
        let symbol = match target.symbol {
            // The anchor of a new item only says which file it goes to.
            Some(_) if is_new && file.is_some() && !is_in_block => None,
            Some(name) => {
                let earlier = added.iter().find(|symbol| {
                    symbol.name == name
                        && target.kinds.iter().any(|kind| kind.as_str() == symbol.kind)
                        && (file.is_none() || symbol.file == file)
                });
                Some(match earlier {
                    Some(symbol) => symbol.clone(),
                    None => resolve_named_symbol(
                        project_root,
                        symbols,
                        target.kinds,
                        name,
                        target.file,
                    )?,
                })
            }
            None => None,
        };
        let file = (file.or_else(|| symbol.as_ref()?.file.clone()))
            .unwrap_or_else(|| main_file(project_root, Path::exists).to_string());
        let new_items: Vec<_> = (operation
            .new_items()
            .map_err(Problem::invalid_target)?
            .into_iter())
        .map(|(kind, name)| pending_symbol(kind.as_str(), &name, &file))
        .collect();
        match operation {
            PatchOperation::AddFunction { .. } | PatchOperation::AddItem { .. } => {
                touched.extend(new_items.iter().cloned());
                // Another session can replace the block that the new method goes to.
                touched.extend(symbol.filter(|_| is_in_block));
            }
            PatchOperation::CreateFile { .. } => touched.push(pending_symbol("file", &file, &file)),
            // Two sessions can add the same import.
            PatchOperation::AddImport { .. } => {}
            PatchOperation::AddDocComment { .. }
            | PatchOperation::ReplaceFunctionBody { .. }
            | PatchOperation::AddMatchArm { .. }
            | PatchOperation::ModifyMatchArm { .. }
            | PatchOperation::AddField { .. }
            | PatchOperation::ReplaceSignature { .. } => touched.extend(symbol),
            // The members of a block go with it.
            PatchOperation::RemoveItem { .. } | PatchOperation::ReplaceItem { .. } => {
                let to_session = |it| symbol_to_session_symbol(project_root, it);
                let key = symbol.as_ref().map(|it| it.key.clone());
                let block = symbols.iter().find(|it| Some(to_session(it).key) == key);
                let members = block.map(|block| symbols.iter().filter(|it| it.is_in(block)));
                touched.extend(members.into_iter().flatten().map(to_session));
                touched.extend(symbol);
            }
        }
        added.extend(new_items);
    }
    touched.sort_by(|lhs, rhs| lhs.key.cmp(&rhs.key));
    touched.dedup_by(|lhs, rhs| lhs.key == rhs.key);
    Ok(touched)
}

/// A symbol that is not in the project yet, and that no session can lock.
fn pending_symbol(kind: &str, name: &str, file: &str) -> SessionSymbol {
    let key = match kind {
        "file" => format!("pending:file:{file}"),
        _ => format!("pending:{kind}:{file}:{name}"),
    };
    SessionSymbol {
        key,
        kind: kind.to_string(),
        name: name.to_string(),
        module: None,
        file: Some(file.to_string()),
        span_start: None,
        span_end: None,
        synthetic: true,
    }
}

fn resolve_named_symbol(
    project_root: &Path,
    symbols: &[SymbolRecord],
    kinds: &[SymbolKind],
    name: &str,
    target_file: Option<&str>,
) -> Result<SessionSymbol, Problem> {
    let kind = match kinds {
        [kind] => kind.as_str(),
        _ => "symbol",
    };
    let target_name = name.trim();
    if target_name.is_empty() {
        return Err(Problem::invalid_target(format!(
            "{kind} target name must not be empty"
        )));
    }
    let expected_file = target_file
        .map(|value| relativize_path(project_root, &resolve_support_path(project_root, value)));
    let mut candidates = symbols
        .iter()
        .filter(|symbol| symbol.is_named(kinds, target_name))
        .filter(|symbol| {
            expected_file.as_ref().is_none_or(|file| {
                relativize_path(project_root, Path::new(&symbol.location.file)) == file.as_str()
            })
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|lhs, rhs| {
        lhs.module
            .cmp(&rhs.module)
            .then(lhs.location.file.cmp(&rhs.location.file))
            .then(lhs.location.span_start.cmp(&rhs.location.span_start))
    });
    choose_symbol(project_root, target_name, &candidates)
}

/// A parent package does not own the declarations of a nested package.
fn session_symbols(root: &Path) -> anyhow::Result<Vec<SymbolRecord>> {
    Ok(SessionIndex::read(root, false)?.symbols)
}

fn resolve_cli_target(
    project_root: &Path,
    target_tokens: &[String],
) -> anyhow::Result<SessionSymbol> {
    let selector = parse_target_selector(target_tokens)?;
    let symbols = session_symbols(project_root)?;
    select_cli_target(project_root, &symbols, &selector)
}

fn select_cli_target(
    project_root: &Path,
    symbols: &[SymbolRecord],
    selector: &TargetSelector,
) -> anyhow::Result<SessionSymbol> {
    let mut candidates = symbols
        .iter()
        .filter(|symbol| {
            symbol.has_name(&selector.name)
                || symbol.is_named(&[symbol.kind], &selector.name)
                || (selector.kind == Some(SymbolKind::Impl)
                    && symbol.is_named(&[SymbolKind::Impl], &format!("impl {}", selector.name)))
        })
        .filter(|symbol| selector.kind.is_none_or(|kind| symbol.kind == kind))
        .filter(|symbol| {
            selector
                .module
                .as_ref()
                .is_none_or(|module| symbol.module.as_ref() == Some(module))
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|lhs, rhs| {
        lhs.kind
            .as_str()
            .cmp(rhs.kind.as_str())
            .then(lhs.module.cmp(&rhs.module))
            .then(lhs.location.file.cmp(&rhs.location.file))
            .then(lhs.location.span_start.cmp(&rhs.location.span_start))
    });

    Ok(choose_symbol(project_root, &selector.name, &candidates)?)
}

fn choose_symbol(
    root: &Path,
    name: &str,
    candidates: &[&SymbolRecord],
) -> Result<SessionSymbol, Problem> {
    match candidates {
        [] => Err(Problem::new(
            "unknown_symbol",
            format!("unknown session target {name}"),
            "refresh_index",
            json!({"selector":name}),
        )),
        [symbol] => Ok(symbol_to_session_symbol(root, symbol)),
        many => {
            let choices: Vec<_> = many
                .iter()
                .map(|symbol| symbol_to_session_symbol(root, symbol))
                .collect();
            let names: Vec<_> = many
                .iter()
                .map(|symbol| {
                    format!(
                        "{} {} ({})",
                        symbol.kind.as_str(),
                        symbol.full_name(),
                        symbol.module.as_deref().unwrap_or("<root>")
                    )
                })
                .collect();
            Err(Problem::new(
                "ambiguous_symbol",
                format!(
                    "ambiguous session target {name}. Choose one of {}",
                    names.join(", ")
                ),
                "disambiguate",
                json!({"selector":name,"candidates":choices}),
            ))
        }
    }
}

fn parse_target_selector(tokens: &[String]) -> anyhow::Result<TargetSelector> {
    if tokens.is_empty() {
        bail!("--for requires a target selector");
    }
    let joined = tokens.join(" ");
    let parts = joined
        .split_whitespace()
        .map(str::to_string)
        .collect::<Vec<_>>();
    if parts.is_empty() {
        bail!("--for requires a non-empty target selector");
    }

    let (kind, raw_name) = if let Some(kind) = parse_kind_label(&parts[0]) {
        if parts.len() < 2 {
            bail!("--for requires a symbol name after `{}`", parts[0]);
        }
        (Some(kind), parts[1..].join(" "))
    } else {
        (None, parts.join(" "))
    };

    let raw_name = raw_name.trim();
    if raw_name.is_empty() {
        bail!("--for requires a non-empty symbol name");
    }
    let (module, name) = split_module_and_name(raw_name);
    Ok(TargetSelector { kind, name, module })
}

fn parse_kind_label(raw: &str) -> Option<SymbolKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "function" | "fn" => Some(SymbolKind::Function),
        "struct" => Some(SymbolKind::Struct),
        "enum" => Some(SymbolKind::Enum),
        "variant" => Some(SymbolKind::Variant),
        "trait" => Some(SymbolKind::Trait),
        "impl" => Some(SymbolKind::Impl),
        "effect" => Some(SymbolKind::Effect),
        "type" => Some(SymbolKind::Type),
        "const" => Some(SymbolKind::Const),
        "module" => Some(SymbolKind::Module),
        _ => None,
    }
}

fn split_module_and_name(raw: &str) -> (Option<String>, String) {
    if let Some((module, name)) = raw.rsplit_once('.') {
        if !module.trim().is_empty() && !name.trim().is_empty() {
            return (Some(module.trim().to_string()), name.trim().to_string());
        }
    }
    (None, raw.trim().to_string())
}

fn ensure_session_exists(state: &SessionState, session_id: &str) -> Result<(), Problem> {
    let detail = json!({"session_id":session_id});
    match state
        .sessions
        .iter()
        .find(|session| session.id == session_id)
    {
        Some(s) if s.closed_ms.is_some() => Err(Problem::new(
            "closed_session",
            format!("session {session_id} is closed"),
            "create_session",
            detail,
        )),
        Some(_) => Ok(()),
        None => Err(Problem::new(
            "unknown_session",
            format!("unknown session {session_id}"),
            "create_session",
            detail,
        )),
    }
}

fn lock_view(lock: &StoredLock, now_ms: u64) -> SessionLockView {
    SessionLockView {
        handle: lock.handle.clone(),
        generation: lock.generation,
        session_id: lock.session_id.clone(),
        operation_id: lock.operation_id.clone(),
        acquired_ms: lock.acquired_ms,
        expires_ms: lock.expires_ms,
        expired: lock_is_expired(lock, now_ms),
        target: lock.target.clone(),
    }
}

fn lock_is_expired(lock: &StoredLock, now_ms: u64) -> bool {
    now_ms >= lock.expires_ms
}

/// Compare both source endings using the spelling of pre-migration grants.
/// Display paths, receipts and edits keep the actual filename, so a rename
/// still invalidates prior reviews.
fn identity_path(file: &str) -> PathBuf {
    with_former_ending(Path::new(file))
}

fn symbol_to_session_symbol(project_root: &Path, symbol: &SymbolRecord) -> SessionSymbol {
    let file = relativize_path(project_root, Path::new(&symbol.location.file));
    let module = symbol.module.clone();
    // The registry namespaces the key by canonical package. A full impl head
    // distinguishes trait implementations on the same type. Spans are navigation
    // data only. Encode components individually so paths cannot alias names.
    let head = match symbol.kind {
        SymbolKind::Impl => Some(symbol.signature.as_str()),
        _ => symbol.container.as_deref(),
    }
    .map(|head| head.split_whitespace().collect::<String>());
    let key = serde_json::json!([
        identity_path(&file),
        &module,
        symbol.kind.as_str(),
        head,
        &symbol.owner,
        &symbol.name
    ]);
    SessionSymbol {
        key: format!("decl:{key}"),
        kind: symbol.kind.as_str().to_string(),
        name: symbol.name.clone(),
        module,
        file: Some(file),
        span_start: Some(symbol.location.span_start),
        span_end: Some(symbol.location.span_end),
        synthetic: false,
    }
}

fn summarize_operations(operations: &[PlannedOperation]) -> Vec<SessionOperationSummary> {
    operations
        .iter()
        .map(|operation| SessionOperationSummary {
            dependencies: operation.dependencies.clone(),
            fingerprint: operation.fingerprint.clone(),
            session_id: operation.session_id.clone(),
            operation_id: operation.operation_id.clone(),
            patch: operation.patch_display.clone(),
            symbols: operation.symbols.clone(),
        })
        .collect()
}

pub(crate) fn require_clean(root: &Path) -> anyhow::Result<()> {
    if journal::pending(root)? {
        return Err(journal::repair(root, "an interrupted transaction is pending").into());
    }
    Ok(())
}

fn load_state(project_root: &Path) -> anyhow::Result<SessionState> {
    let path = state_path(project_root);
    if !path.exists() {
        return Ok(SessionState {
            history: Default::default(),
            completed: BTreeMap::new(),
            schema_version: SESSION_SCHEMA_VERSION,
            next_session_seq: default_next_session_seq(),
            next_generation: 1,
            sessions: Vec::new(),
            locks: Vec::new(),
        });
    }
    let raw =
        fs::read_to_string(&path).with_context(|| format!("failed to read {}", path.display()))?;
    let mut state = serde_json::from_str::<SessionState>(&raw)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    if state.schema_version == 1 {
        migrate_span_keys(project_root, &mut state)?;
    }
    state.upgrade_leases()?;
    if state.schema_version != SESSION_SCHEMA_VERSION {
        return Err(Problem::new(
            "unsupported_registry",
            format!(
                "unsupported session state schema version {} in {}. Back up the registry and use a compatible compiler",
                state.schema_version, path.display()
            ),
            "check_compiler",
            json!({"version": state.schema_version, "supported": SESSION_SCHEMA_VERSION}),
        ).into());
    }
    state.sessions.sort_by(|lhs, rhs| lhs.id.cmp(&rhs.id));
    sort_locks(&mut state.locks);
    Ok(state)
}

/// Old entries did not store the owner of a method. Only upgrade selectors
/// that have a single unqualified declaration. A guessed owner could let a
/// second client take the real lease. A read never writes back this upgrade.
fn migrate_span_keys(root: &Path, state: &mut SessionState) -> anyhow::Result<()> {
    let mut keys = BTreeSet::new();
    if !state.locks.is_empty() {
        let symbols = session_symbols(root)?;
        for lock in &mut state.locks {
            let old = &lock.target;
            let mut matches = symbols.iter().filter(|symbol| {
                symbol.kind.as_str() == old.kind
                    && symbol.name == old.name
                    && symbol.module == old.module
                    && old.file.as_deref().is_some_and(|file| {
                        let local = relativize_path(root, Path::new(&symbol.location.file));
                        identity_path(file) == identity_path(&local)
                    })
            });
            let candidate = matches.next().filter(|symbol| {
                matches.next().is_none()
                    && symbol.owner.is_none()
                    && symbol.container.is_none()
                    && symbol.kind != SymbolKind::Impl
            });
            let Some(symbol) = candidate else {
                bail!("cannot safely upgrade legacy lease {} for {}. Stop old clients, back up state and release or reconcile this grant before upgrading", old.key, lock.session_id);
            };
            let target = symbol_to_session_symbol(root, symbol);
            if !keys.insert(target.key.clone()) {
                bail!("overlapping legacy leases for {}. Stop clients, back up state and reconcile owners before upgrading", target.name);
            }
            lock.target = target;
        }
    }
    state.schema_version = 2;
    Ok(())
}

fn with_state_mut<T>(
    project_root: &Path,
    now_ms: Option<u64>,
    op: impl FnOnce(&mut SessionState) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    fs::create_dir_all(sessions_root(project_root))
        .with_context(|| format!("failed to create {}", sessions_root(project_root).display()))?;
    let _writer = crate::project_root::writer_guard(project_root)?;
    let _guard = acquire_state_lock(project_root)?;
    let mut state = load_state(project_root)?;
    let before = state.clone();
    let output = op(&mut state)?;
    if before != state {
        activity::transitions(&before, &mut state, now_ms.unwrap_or_else(current_time_ms))?;
        write_state(project_root, &state)?;
    }
    Ok(output)
}

fn acquire_state_lock(project_root: &Path) -> anyhow::Result<StateLockGuard> {
    acquire_state_lock_with_options(
        project_root,
        LOCK_WAIT_RETRIES,
        LOCK_WAIT_INTERVAL_MS,
        stale_lock_ttl_ms(),
    )
}

fn acquire_state_lock_with_options(
    project_root: &Path,
    retries: usize,
    wait_interval_ms: u64,
    stale_lock_ttl_ms: u64,
) -> anyhow::Result<StateLockGuard> {
    let path = sessions_root(project_root).join(STATE_LOCK_NAME);
    let mut last_observation = None;
    for _ in 0..retries {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                let metadata = StateLockMetadata::current();
                write_lock_metadata(&mut file, &metadata)?;
                return Ok(StateLockGuard { path });
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                if let Some(observation) = inspect_and_reclaim_state_lock(&path, stale_lock_ttl_ms)
                {
                    if observation.summary.starts_with("reclaimed stale lock") {
                        eprintln!(
                            "liyana session: {} ({})",
                            observation.summary,
                            path.display()
                        );
                        last_observation = Some(observation.summary);
                        continue;
                    }
                    last_observation = Some(observation.summary);
                }
                thread::sleep(Duration::from_millis(wait_interval_ms));
            }
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("failed to acquire state lock {}", path.display()));
            }
        }
    }
    let observation = last_observation.unwrap_or_else(|| "lock metadata unavailable".to_string());
    bail!(
        "timed out waiting for session state lock {} ({observation}); if owner is no longer running, remove the lock file and retry",
        path.display(),
    )
}

fn write_lock_metadata(file: &mut fs::File, metadata: &StateLockMetadata) -> anyhow::Result<()> {
    let encoded = serde_json::to_vec(metadata).context("failed to encode lock metadata")?;
    file.write_all(&encoded)
        .context("failed to write lock metadata")?;
    file.flush().context("failed to flush lock metadata")?;
    Ok(())
}

fn inspect_and_reclaim_state_lock(path: &Path, stale_lock_ttl_ms: u64) -> Option<LockObservation> {
    let now_ms = current_time_ms();
    match read_lock_metadata(path) {
        Ok(metadata) => {
            let age_ms = now_ms.saturating_sub(metadata.created_ms);
            let same_host = metadata.host == current_host_identifier();
            let alive = if same_host {
                process_is_alive(metadata.pid)
            } else {
                None
            };
            let stale_by_pid = same_host && matches!(alive, Some(false));
            let stale_by_age =
                same_host && age_ms > stale_lock_ttl_ms && !matches!(alive, Some(true));
            if (stale_by_pid || stale_by_age) && reclaim_state_lock_file(path) {
                let reason = if stale_by_pid {
                    "owner process is no longer alive"
                } else {
                    "lock age exceeded stale TTL"
                };
                return Some(LockObservation {
                    summary: format!(
                        "reclaimed stale lock pid={} host={} age_ms={} reason={reason}",
                        metadata.pid, metadata.host, age_ms
                    ),
                });
            }
            let alive_status = match alive {
                Some(true) => "alive",
                Some(false) => "dead",
                None => "unknown",
            };
            Some(LockObservation {
                summary: format!(
                    "lock owner pid={} host={} age_ms={} alive={alive_status}",
                    metadata.pid, metadata.host, age_ms
                ),
            })
        }
        Err(reason) => Some(LockObservation {
            summary: format!("malformed lock metadata: {reason}"),
        }),
    }
}

fn reclaim_state_lock_file(path: &Path) -> bool {
    let reclaimed = path.with_file_name(format!(
        "{}.reclaimed-{}-{}",
        STATE_LOCK_NAME,
        std::process::id(),
        current_time_ms()
    ));
    match fs::rename(path, &reclaimed) {
        Ok(()) => {
            let _ = fs::remove_file(reclaimed);
            true
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => false,
    }
}

fn read_lock_metadata(path: &Path) -> Result<StateLockMetadata, String> {
    let raw = fs::read_to_string(path).map_err(|err| err.to_string())?;
    match serde_json::from_str::<StateLockMetadata>(&raw) {
        Ok(metadata) => Ok(metadata),
        Err(json_err) => {
            let trimmed = raw.trim();
            if let Ok(pid) = trimmed.parse::<u32>() {
                return Ok(StateLockMetadata {
                    schema_version: 0,
                    pid,
                    host: current_host_identifier(),
                    created_ms: 0,
                    process_hint: "legacy_pid_only".to_string(),
                });
            }
            Err(format!("{} (raw: {})", json_err, trimmed))
        }
    }
}

fn stale_lock_ttl_ms() -> u64 {
    crate::settings::var("LIYANA_SESSION_LOCK_STALE_MS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_STALE_LOCK_TTL_MS)
}

fn current_host_identifier() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "unknown-host".to_string())
}

fn process_is_alive(pid: u32) -> Option<bool> {
    if pid == std::process::id() {
        return Some(true);
    }
    #[cfg(unix)]
    {
        if pid == 0 || pid > i32::MAX as u32 {
            return Some(false);
        }
        std::process::Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .ok()
            .map(|status| status.success())
    }
    #[cfg(windows)]
    {
        // `tasklist` rejects out-of-range filter values; real PIDs stay well below i32::MAX.
        if pid == 0 || pid > i32::MAX as u32 {
            return Some(false);
        }
        // `tasklist` prints one quoted CSV row per match; the quoted PID check avoids
        // depending on the localized "no tasks" message.
        let output = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let rows = String::from_utf8_lossy(&output.stdout);
        return Some(rows.contains(&format!("\",\"{pid}\",")));
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

fn write_state(project_root: &Path, state: &SessionState) -> anyhow::Result<()> {
    journal::replace_state(project_root, state)
}

pub(crate) fn sessions_root(project_root: &Path) -> PathBuf {
    folder_of_user(project_root, SESSIONS)
}

fn state_path(project_root: &Path) -> PathBuf {
    sessions_root(project_root).join(STATE_FILE_NAME)
}

fn current_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn default_session_schema_version() -> u32 {
    1 // The initial format also accepted a missing version.
}

fn default_next_session_seq() -> u64 {
    1
}

fn sort_locks(locks: &mut [StoredLock]) {
    locks.sort_by(|lhs, rhs| {
        lhs.target
            .key
            .cmp(&rhs.target.key)
            .then(lhs.session_id.cmp(&rhs.session_id))
            .then(lhs.operation_id.cmp(&rhs.operation_id))
    });
}

fn resolve_support_path(project_root: &Path, raw: &str) -> PathBuf {
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        path
    } else {
        project_root.join(path)
    }
}

fn relativize_path(project_root: &Path, path: &Path) -> String {
    let canonical_root = machine_paths::canonical_machine_path_buf(project_root);
    let canonical_path = machine_paths::canonical_machine_path_buf(path);
    if let Ok(relative) = canonical_path.strip_prefix(&canonical_root) {
        return machine_paths::normalize_separators_path(relative);
    }
    machine_paths::canonical_machine_path(&canonical_path)
}

fn display_path(path: &Path) -> String {
    machine_paths::canonical_machine_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patch_protocol::PatchMode;
    use serde_json::json;
    use tempfile::tempdir;

    #[test]
    fn source_migration_keeps_only_the_declaration_identity() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        write_session_fixture(root);
        fs::rename(root.join("src/main.liy"), root.join("src/main.aic")).unwrap();
        fs::write(
            root.join("liyana.toml"),
            "[package]\nname = \"session_fixture\"\n",
        )
        .unwrap();
        let canonical = session_root(root).unwrap();
        let root = canonical.as_path();
        let mut symbol = session_symbols(root)
            .unwrap()
            .into_iter()
            .find(|symbol| symbol.name == "handle_result")
            .unwrap();
        let original = symbol_to_session_symbol(root, &symbol);
        assert_eq!(original.file.as_deref(), Some("src/main.aic"));
        let new_path = Path::new(&symbol.location.file).with_extension("liy");
        fs::rename(&symbol.location.file, &new_path).unwrap();
        symbol.location.file = new_path.to_string_lossy().into_owned();
        let renamed = symbol_to_session_symbol(root, &symbol);
        assert_eq!(renamed.key, original.key);
        assert_eq!(renamed.file.as_deref(), Some("src/main.liy"));
        assert_ne!(identity_path("src/a.liy"), identity_path("src/b.aic"));
        assert_ne!(
            identity_path("src/a.liy.tmp"),
            identity_path("src/a.aic.tmp")
        );
        assert_ne!(identity_path("src/a.liy"), identity_path("tests/a.aic"));
    }

    #[test]
    fn batch_write_failure_preserves_prior_grants() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        write_session_fixture(root);
        let owner = create_session(root, None, Some(100)).unwrap().session.id;
        let targets = ["handle_result".to_owned(), "helper_status".to_owned()];
        leases::acquire_many(root, &owner, &targets[..1], 100, None, Some(100)).unwrap();
        let before = fs::read(state_path(root)).unwrap();
        // Even where running as root, a directory cannot be opened as a file.
        fs::create_dir(sessions_root(root).join(format!(".state-{}.tmp", std::process::id())))
            .unwrap();
        let err = leases::acquire_many(root, &owner, &targets, 100, None, Some(101)).unwrap_err();
        assert!(err.to_string().contains("failed to write"), "{err}");
        assert_eq!(fs::read(state_path(root)).unwrap(), before);
    }

    pub(super) fn write_session_fixture(root: &Path) {
        fs::create_dir_all(root.join("src")).expect("mkdir src");
        fs::write(
            root.join("liyana.toml"),
            "[package]\nname = \"session_fixture\"\nmain = \"src/main.liy\"\n",
        )
        .expect("write manifest");
        fs::write(
            root.join("src/main.liy"),
            concat!(
                "module demo.session;\n",
                "struct Config {\n",
                "    port: Int\n",
                "}\n",
                "fn helper_status(x: Int) -> Int {\n",
                "    x\n",
                "}\n",
                "fn handle_result(x: Result[Int, Int]) -> Int {\n",
                "    match x {\n",
                "        Ok(v) => v,\n",
                "        Err(e) => helper_status(e),\n",
                "    }\n",
                "}\n",
                "fn main() -> Int {\n",
                "    handle_result(Ok(1))\n",
                "}\n",
            ),
        )
        .expect("write source");
    }

    fn write_state_lock_metadata(root: &Path, metadata: &StateLockMetadata) {
        let sessions_root = super::sessions_root(root);
        fs::create_dir_all(&sessions_root).expect("create sessions dir");
        let lock_path = sessions_root.join(STATE_LOCK_NAME);
        let encoded = serde_json::to_vec(metadata).expect("encode lock metadata");
        fs::write(&lock_path, encoded).expect("write lock metadata");
    }

    #[test]
    fn orphan_state_lock_file_is_reclaimed_automatically() {
        let dir = tempdir().expect("tempdir");
        write_session_fixture(dir.path());
        write_state_lock_metadata(
            dir.path(),
            &StateLockMetadata {
                schema_version: STATE_LOCK_SCHEMA_VERSION,
                pid: u32::MAX,
                host: current_host_identifier(),
                created_ms: current_time_ms(),
                process_hint: "orphan-test".to_string(),
            },
        );

        let created = create_session(dir.path(), Some("auto-recover"), Some(100))
            .expect("session create should reclaim stale lock");
        assert_eq!(created.session.id, "sess-0001");
        assert!(!sessions_root(dir.path()).join(STATE_LOCK_NAME).exists());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn process_alive_rejects_non_process_pid_values() {
        assert_eq!(process_is_alive(0), Some(false));
        assert_eq!(process_is_alive(u32::MAX), Some(false));
        assert_eq!(process_is_alive(std::process::id()), Some(true));
    }

    #[test]
    fn live_state_lock_is_not_reclaimed_and_timeout_contains_metadata() {
        let dir = tempdir().expect("tempdir");
        write_session_fixture(dir.path());
        let pid = std::process::id();
        write_state_lock_metadata(
            dir.path(),
            &StateLockMetadata {
                schema_version: STATE_LOCK_SCHEMA_VERSION,
                pid,
                host: current_host_identifier(),
                created_ms: 0,
                process_hint: "live-lock-test".to_string(),
            },
        );

        let err = acquire_state_lock_with_options(dir.path(), 3, 1, 1)
            .expect_err("live owner lock should not be reclaimed");
        let text = err.to_string();
        assert!(text.contains("timed out waiting for session state lock"));
        assert!(text.contains("pid="));
        assert!(text.contains("alive=alive"));
        assert!(text.contains("remove the lock file and retry"));
        assert!(sessions_root(dir.path()).join(STATE_LOCK_NAME).exists());
    }

    #[test]
    fn malformed_lock_metadata_falls_back_to_retry_with_guidance() {
        let dir = tempdir().expect("tempdir");
        write_session_fixture(dir.path());
        let sessions_root = sessions_root(dir.path());
        fs::create_dir_all(&sessions_root).expect("create sessions dir");
        fs::write(sessions_root.join(STATE_LOCK_NAME), b"not-json").expect("write malformed lock");

        let err = acquire_state_lock_with_options(dir.path(), 3, 1, 1)
            .expect_err("malformed lock metadata should not be reclaimed automatically");
        let text = err.to_string();
        assert!(text.contains("malformed lock metadata"));
        assert!(text.contains("remove the lock file and retry"));
        assert!(sessions_root.join(STATE_LOCK_NAME).exists());
    }

    #[test]
    fn unit_lock_reclaim_is_deterministic() {
        let dir = tempdir().expect("tempdir");
        write_session_fixture(dir.path());
        let first = create_session(dir.path(), Some("alpha"), Some(100)).expect("create alpha");
        let second = create_session(dir.path(), Some("beta"), Some(101)).expect("create beta");

        let acquire = acquire_lock(
            dir.path(),
            &first.session.id,
            &["function".to_string(), "handle_result".to_string()],
            10,
            Some("op-a"),
            Some(1_000),
        )
        .expect("acquire first");
        assert!(acquire.ok);

        let denied = acquire_lock(
            dir.path(),
            &second.session.id,
            &["function".to_string(), "handle_result".to_string()],
            10,
            Some("op-b"),
            Some(1_005),
        )
        .expect("deny second");
        assert!(!denied.ok);
        assert_eq!(denied.denied_by.as_deref(), Some(first.session.id.as_str()));

        let reclaimed = acquire_lock(
            dir.path(),
            &second.session.id,
            &["function".to_string(), "handle_result".to_string()],
            10,
            Some("op-b"),
            Some(1_020),
        )
        .expect("reclaim second");
        assert!(reclaimed.ok);
        assert_eq!(
            reclaimed.reclaimed_from.as_deref(),
            Some(first.session.id.as_str())
        );
    }

    #[test]
    fn unit_conflict_analysis_reports_symbol_overlap_and_missing_locks() {
        let dir = tempdir().expect("tempdir");
        write_session_fixture(dir.path());
        let first = create_session(dir.path(), None, Some(10)).expect("create first");
        let second = create_session(dir.path(), None, Some(11)).expect("create second");

        let left_patch = dir.path().join("left.json");
        let right_patch = dir.path().join("right.json");
        let plan = dir.path().join("plan.json");
        fs::write(
            &left_patch,
            serde_json::to_vec_pretty(&json!({
                "operations": [
                    {
                        "kind": "modify_match_arm",
                        "target_file": "src/main.liy",
                        "target_function": "handle_result",
                        "match_index": 0,
                        "arm_pattern": "Err(e)",
                        "new_body": "helper_status(0 - e)"
                    }
                ]
            }))
            .expect("encode left patch"),
        )
        .expect("write left patch");
        fs::write(
            &right_patch,
            serde_json::to_vec_pretty(&json!({
                "operations": [
                    {
                        "kind": "modify_match_arm",
                        "target_file": "src/main.liy",
                        "target_function": "handle_result",
                        "match_index": 0,
                        "arm_pattern": "Err(e)",
                        "new_body": "0"
                    }
                ]
            }))
            .expect("encode right patch"),
        )
        .expect("write right patch");
        fs::write(
            &plan,
            serde_json::to_vec_pretty(&json!({
                "operations": [
                    {
                        "session_id": first.session.id,
                        "operation_id": "op-left",
                        "patch": left_patch.file_name().and_then(|value| value.to_str()).expect("left file name")
                    },
                    {
                        "session_id": second.session.id,
                        "operation_id": "op-right",
                        "patch": right_patch.file_name().and_then(|value| value.to_str()).expect("right file name")
                    }
                ]
            }))
            .expect("encode plan"),
        )
        .expect("write plan");

        let response =
            validate_merge(dir.path(), &plan, false, Some(100)).expect("merge validation");
        assert!(!response.valid);
        assert!(response
            .conflicts
            .iter()
            .any(|conflict| conflict.kind == "symbol_overlap"));
    }

    /// One plan entry for each document, each with a session of its own.
    pub(super) fn write_plan(root: &Path, documents: &[serde_json::Value]) -> PathBuf {
        let mut entries = Vec::new();
        for (index, operations) in documents.iter().enumerate() {
            let session = create_session(root, None, Some(10)).expect("create session");
            let patch = format!("patch_{index}.json");
            let document = match operations.is_array() {
                true => json!({ "operations": operations }),
                false => operations.clone(),
            };
            fs::write(root.join(&patch), document.to_string()).expect("write patch");
            entries.push(json!({
                "session_id": session.session.id,
                "operation_id": format!("op-{index}"),
                "patch": patch
            }));
        }
        let plan = root.join("plan.json");
        fs::write(&plan, json!({ "operations": entries }).to_string()).expect("write plan");
        plan
    }

    #[test]
    fn a_plan_with_the_receipt_of_an_old_preview_is_a_conflict() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        write_session_fixture(root);
        let mut document = json!({ "operations": [
            { "kind": "add_item", "target_file": "src/main.liy", "source": "const LIMIT: Int = 1;" }
        ] });
        let patch = root.join("patch.json");
        fs::write(&patch, document.to_string()).expect("write patch");
        let preview = patch_protocol::run_patch(root, &patch, PatchMode::Preview, true);
        document["receipt"] = json!(preview.expect("a preview").receipt.expect("a receipt"));

        let plan = write_plan(root, &[document]);
        let merge = || validate_merge(root, &plan, false, Some(100)).expect("merge validation");
        assert!(merge().valid);
        let main = root.join("src/main.liy");
        let text = fs::read_to_string(&main).expect("read main") + "\n// newer\n";
        fs::write(&main, text).expect("write main");
        let conflicts = detect_conflicts(root, &plan).expect("conflicts").conflicts;
        assert_eq!(merge().conflicts, conflicts);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].kind, "patch_receipt");
        assert!(conflicts[0]
            .message
            .contains("files changed after the preview"));
    }

    #[test]
    fn a_merge_sees_the_files_and_items_that_documents_add() {
        let dir = tempdir().expect("tempdir");
        // A dependency outside of the project.
        let root = dir.path().join("app");
        write_session_fixture(&root);
        let mut manifest = fs::read_to_string(root.join("liyana.toml")).expect("read manifest");
        manifest.push_str("\n[dependencies]\nutil = { path = \"../util\" }\n");
        fs::write(root.join("liyana.toml"), manifest).expect("write manifest");
        write_session_fixture(&dir.path().join("util"));
        let manifest = "[package]\nname = \"util\"\nmain = \"src/main.liy\"\n";
        fs::write(dir.path().join("util/liyana.toml"), manifest).expect("write manifest");
        let util = "module util.main;\npub fn twice(x: Int) -> Int {\n    x + x\n}\n";
        fs::write(dir.path().join("util/src/main.liy"), util).expect("write util");

        let new_file = |name: &str| {
            json!([
                {
                    "kind": "create_file",
                    "target_file": format!("src/demo/{name}.liy"),
                    "content": format!("module demo.{name};\nfn {name}() -> Int {{\n    1\n}}\n")
                },
                {
                    "kind": "replace_function_body",
                    "target_function": name,
                    "new_body": "twice(2)"
                },
                {
                    "kind": "add_import",
                    "target_file": format!("src/demo/{name}.liy"),
                    "module": "util.main"
                },
                { "kind": "add_import", "module": "std.vec" }
            ])
        };
        // A spec file has no item of a program.
        let mut left = new_file("left");
        left.as_array_mut().expect("operations").push(json!({
            "kind": "create_file",
            "target_file": "specs/left.liy",
            "content": "spec fn left() -> Int {\n    ensures result > 0\n}\n"
        }));
        let plan = write_plan(&root, &[left, new_file("right")]);
        let response = validate_merge(&root, &plan, false, Some(100)).expect("merge validation");
        assert!(response.valid, "{:#?}", response);
        assert_eq!(
            response.merged_files,
            [
                "specs/left.liy",
                "src/demo/left.liy",
                "src/demo/right.liy",
                "src/main.liy"
            ]
        );
        let keys: Vec<_> = (response.operations[0].symbols.iter())
            .map(|symbol| symbol.key.as_str())
            .collect();
        assert_eq!(
            keys,
            [
                "pending:file:specs/left.liy",
                "pending:file:src/demo/left.liy",
                "pending:function:src/demo/left.liy:left"
            ]
        );
        assert!(!root.join("src/demo").exists());

        let item = |value: &str| json!([{ "kind": "add_item", "source": format!("const LIMIT: Int = {value};") }]);
        let plan = write_plan(&root, &[item("1"), item("2")]);
        let response = detect_conflicts(&root, &plan).expect("conflicts");
        let conflict = response.conflicts.first().expect("a conflict");
        assert_eq!(conflict.kind, "symbol_overlap");
        assert!(conflict
            .message
            .ends_with("pending:const:src/main.liy:LIMIT"));
    }

    #[test]
    fn a_block_overlaps_with_its_methods() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        write_session_fixture(root);
        let main = "module app.main;\nstruct P {\n    x: Int,\n}\nimpl P {\n    fn a(self) -> Int {\n        1\n    }\n    fn b(self) -> Int {\n        2\n    }\n}\nfn main() -> Int {\n    0\n}\n";
        fs::write(root.join("src/main.liy"), main).expect("write main");
        let remove = |symbol: &str| json!([{ "kind": "remove_item", "symbol": symbol }]);
        let method = |name: &str| {
            json!([{
                "kind": "add_function",
                "after_symbol": "P::a",
                "function": { "name": name, "params": [{ "name": "self" }], "return_type": "Int", "body": "3" }
            }])
        };
        let conflicts = |left: &serde_json::Value, right: &serde_json::Value| {
            let plan = write_plan(root, &[left.clone(), right.clone()]);
            let found = check_plan(root, &plan, true, None)
                .expect("conflicts")
                .conflicts;
            found
                .iter()
                .map(|it| it.kind.clone())
                .collect::<BTreeSet<_>>()
        };
        let overlap = BTreeSet::from(["symbol_overlap".to_string()]);
        let signature = json!([{ "kind": "replace_signature", "target_function": "P::a", "requires": "self.x > 0" }]);
        assert_eq!(conflicts(&remove("impl P"), &signature), overlap);
        assert_eq!(conflicts(&remove("impl P"), &method("c")), overlap);
        assert_eq!(conflicts(&method("c"), &method("c")), overlap);
        assert_eq!(conflicts(&remove("P::b"), &signature), BTreeSet::new());
        assert_eq!(conflicts(&remove("P"), &remove("P::b")), BTreeSet::new());
    }
}
