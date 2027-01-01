//! The CLI and JSON-RPC share validation, domain errors and wire versions.
//! Only the transports know how the request was encoded.

use super::*;
use serde_json::{json, Value};

pub(super) const EXTENDED: &str = "1.2";

#[derive(Debug, Clone, clap::Subcommand)]
pub enum SessionAction {
    Create {
        #[arg(long)]
        label: Option<String>,
    },
    List,
    /// Release all grants and retire a session permanently.
    Close {
        session: String,
    },
    Lock {
        #[command(subcommand)]
        command: LockAction,
    },
    Conflicts {
        plan: PathBuf,
        /// Check overlaps without requiring ownership. Cannot authorize publication.
        #[arg(long)]
        overlap_only: bool,
        /// Reject an incomplete symbol index.
        #[arg(long)]
        strict: bool,
    },
    /// Publish only the exact change returned by session plan.
    Apply {
        plan: PathBuf,
        #[arg(long)]
        request_id: String,
        #[arg(long, value_name = "FILE")]
        receipt: Option<ReceiptSource>,
        #[arg(long)]
        offline: bool,
    },
    /// Read committed local transitions after a sequence number.
    Activity {
        #[arg(long, default_value_t = 0)]
        after: u64,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Reconcile a proposal or review with completed work and current ownership.
    Handover {
        plan: Option<PathBuf>,
        #[arg(long, value_name = "FILE")]
        receipt: Option<ReceiptSource>,
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Finish or roll back an interrupted local publication.
    Recover,
    /// Review the combined overlay and obtain a receipt for a valid plan.
    Plan {
        plan: PathBuf,
        /// Include semantic changes, callers and related test recommendations.
        #[arg(long)]
        impact: bool,
        /// Include suggested preparation groups for this revision.
        #[arg(long)]
        groups: bool,
        /// Reject suggestions based on a different review.
        #[arg(long)]
        if_revision: Option<String>,
        /// Maximum callers to traverse per affected selector.
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long)]
        offline: bool,
    },
    Merge {
        plan: PathBuf,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        strict: bool,
    },
}

#[derive(Debug, Clone, clap::Subcommand)]
pub enum LockAction {
    Acquire {
        session: String,
        #[arg(long = "for", value_name = "TARGET", num_args = 1.., required = true)]
        target: Vec<String>,
        #[arg(long, default_value_t = default_lease_ms(), value_name = "N")]
        lease_ms: u64,
        #[arg(long)]
        operation_id: Option<String>,
        /// Grant nothing if any project source could not be indexed.
        #[arg(long)]
        strict: bool,
    },
    /// Acquire a whole set or report every blocker without changing any grant.
    AcquireMany {
        session: String,
        /// Repeat once per selector. Quote a selector containing spaces.
        #[arg(long = "for", value_name = "TARGET")]
        targets: Vec<String>,
        #[arg(long, default_value_t=default_lease_ms(), value_name="N")]
        lease_ms: u64,
        #[arg(long)]
        if_revision: Option<String>,
    },
    Renew {
        session: String,
        #[arg(long)]
        handle: String,
        #[arg(long)]
        generation: u64,
        #[arg(long, default_value_t=default_lease_ms(),value_name="N")]
        lease_ms: u64,
    },
    Release {
        session: String,
        #[arg(long="for",value_name="TARGET",num_args=1..,required_unless_present="handle",conflicts_with="handle")]
        target: Vec<String>,
        #[arg(long, requires = "generation")]
        handle: Option<String>,
        #[arg(long, requires = "handle")]
        generation: Option<u64>,
    },
}

#[derive(Debug)]
pub struct SessionReply {
    pub ok: bool,
    pub json: Value,
    pub text: String,
}

impl SessionReply {
    pub(super) fn new(body: impl Serialize, text: String, ok: bool) -> anyhow::Result<Self> {
        Ok(Self {
            ok,
            json: serde_json::to_value(body)?,
            text,
        })
    }

    pub(super) fn with_operations(
        mut self,
        operations: &[SessionOperationSummary],
        extended: bool,
    ) -> Self {
        if extended {
            for (i, operation) in operations.iter().enumerate() {
                self.json["operations"][i]["fingerprint"] = json!(operation.fingerprint);
                self.json["operations"][i]["depends_on"] = json!(operation.dependencies);
            }
        }
        self
    }

    pub(super) fn with_conflicts(
        mut self,
        conflicts: &[SessionConflictEntry],
        extended: bool,
    ) -> Self {
        for (i, conflict) in conflicts.iter().enumerate() {
            let cause = conflict.problem();
            if extended {
                self.json["conflicts"][i]["cause"] = json!(cause);
            }
            self.text
                .push_str(&format!("\n{} ({})", conflict.message, cause.recovery));
        }
        self
    }

    fn lock(r: &SessionLockResponse, extended: bool) -> anyhow::Result<Self> {
        let mut reply = Self::new(r, format_lock_text(r), r.ok)?;
        if extended {
            if let Some(lock) = &r.lock {
                reply.json["lock"] = leases::wire_lock(lock);
                reply.text.push_str(&format!(
                    "\nhandle={} generation={}",
                    lock.handle, lock.generation
                ));
            }
        }
        if extended && !r.ok {
            let (kind, recovery) = if r.denied_by.is_some() {
                ("lock_ownership", "wait")
            } else {
                ("lock_missing", "reacquire")
            };
            reply.json["error"] = json!(Problem::new(
                kind,
                &r.message,
                recovery,
                json!({"session_id":r.session_id,"owner":r.denied_by,"expires_ms":r.lock.as_ref().map(|l|l.expires_ms)})
            ));
        }
        Ok(reply)
    }

    pub(super) fn with_index(mut self, index: &IndexStatus, extended: bool) -> Self {
        if extended {
            self.json["index"] = json!(index);
        }
        if !index.complete {
            for warning in &index.skipped_files {
                if !extended && self.json.get("message").is_some() {
                    self.json["message"] = json!(format!(
                        "{}. Skipped {} ({})",
                        self.json["message"].as_str().unwrap_or_default(),
                        warning.file,
                        warning.summary
                    ));
                }
                self.text.push_str(&format!(
                    "\nwarning: skipped {} ({})",
                    warning.file, warning.summary
                ));
            }
        }
        self
    }
}

/// Expected failures travel in the result of a 1.2 request. A malformed
/// transport request continues to use JSON-RPC invalid_params.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(super) struct Problem {
    pub kind: &'static str,
    pub message: String,
    pub recovery: &'static str,
    pub details: Value,
}

impl SessionConflictEntry {
    pub(super) fn problem(&self) -> Problem {
        self.cause.clone().unwrap_or_else(|| {
            let (kind, recovery) = match self.kind.as_str() {
                "lock_missing" => ("lock_missing", "reacquire"),
                "unknown_session" => ("unknown_session", "create_session"),
                "closed_session" => ("closed_session", "create_session"),
                "symbol_overlap" => ("symbol_overlap", "manual_resolution"),
                "patch_document" => ("patch_document", "fix_document"),
                _ => ("invalid_operation", "fix_plan"),
            };
            Problem::new(kind, &self.message, recovery, json!({}))
        })
    }
}

impl Problem {
    pub(super) fn invalid_target(message: String) -> Self {
        Self::new("invalid_target", message, "fix_document", json!({}))
    }

    pub(super) fn patch(conflict: &patch_protocol::PatchConflict) -> Self {
        let (kind, action) = if conflict.stale.is_some() {
            ("patch_receipt", "preview_again")
        } else {
            ("patch_conflict", "manual_resolution")
        };
        Self::new(kind, &conflict.message, action, json!(conflict))
    }

    pub(super) fn new(
        kind: &'static str,
        message: impl Into<String>,
        recovery: &'static str,
        details: Value,
    ) -> Self {
        Self {
            kind,
            message: message.into(),
            recovery,
            details,
        }
    }

    fn reply(&self) -> SessionReply {
        SessionReply {
            ok: false,
            text: format!(
                "{} ({}). Recovery: {}",
                self.message, self.kind, self.recovery
            ),
            json: json!({"phase":SESSION_PHASE,"protocol_version":EXTENDED,"command":"error","ok":false,"error":self}),
        }
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Problem {}

pub fn json_failure(err: &anyhow::Error) -> Value {
    let fallback = Problem::new(
        "session_error",
        format!("{err:#}"),
        "inspect_project",
        json!({}),
    );
    err.downcast_ref::<Problem>()
        .unwrap_or(&fallback)
        .reply()
        .json
}

#[derive(Debug, Serialize)]
pub(super) struct IndexStatus {
    pub complete: bool,
    pub skipped_files: Vec<symbol_query::SymbolIndexWarning>,
}

pub(super) struct SessionIndex {
    pub symbols: Vec<SymbolRecord>,
    pub status: IndexStatus,
}

impl SessionIndex {
    pub(super) fn read(root: &Path, strict: bool) -> anyhow::Result<Self> {
        let (mut symbols, mut skipped_files) = symbol_query::list_symbols_and_skipped(root)?;
        // A nested package has a separate registry and cannot be leased here.
        let belongs = |raw: &str| {
            let file = Path::new(raw);
            file.starts_with(root)
                && crate::project_root::find_manifest_root(file).is_none_or(|owner| owner == root)
        };
        symbols.retain(|symbol| belongs(&symbol.location.file));
        skipped_files.retain(|warning| belongs(&warning.file));
        for warning in &mut skipped_files {
            warning.file = relativize_path(root, Path::new(&warning.file));
        }
        let status = IndexStatus {
            complete: skipped_files.is_empty(),
            skipped_files,
        };
        if strict && !status.complete {
            return Err(Problem::new(
                "symbol_index_partial",
                format!(
                    "cannot resolve ownership until all sources parse. First skipped file: {}",
                    status.skipped_files[0].file
                ),
                "repair_index",
                json!({"index":status}),
            )
            .into());
        }
        Ok(Self { symbols, status })
    }
}

impl SessionAction {
    fn needs_extended(&self) -> bool {
        match self {
            Self::Close { .. }
            | Self::Apply { .. }
            | Self::Activity { .. }
            | Self::Handover { .. }
            | Self::Recover
            | Self::Plan { .. }
            | Self::Lock {
                command:
                    LockAction::AcquireMany { .. }
                    | LockAction::Renew { .. }
                    | LockAction::Release {
                        handle: Some(_), ..
                    },
            } => true,
            Self::Lock {
                command: LockAction::Acquire { strict, .. },
            }
            | Self::Merge { strict, .. } => *strict,
            Self::Conflicts {
                strict,
                overlap_only,
                ..
            } => *strict || *overlap_only,
            _ => false,
        }
    }
}

/// Run a session command using the highest version the client accepts.
pub fn execute(
    project: &Path,
    now_ms: Option<u64>,
    protocol: Option<&str>,
    action: SessionAction,
) -> anyhow::Result<SessionReply> {
    let extended = protocol.map_or_else(|| action.needs_extended(), |v| v == EXTENDED);
    if action.needs_extended() && !extended {
        bail!("parameter 'protocol' must be 1.2 for this command");
    }
    let result = run(project, now_ms, extended, action);
    match result {
        Ok(mut reply) => {
            if extended {
                reply.json["protocol_version"] = json!(EXTENDED);
            }
            Ok(reply)
        }
        Err(error) if extended => {
            if let Some(problem) = error.downcast_ref::<Problem>() {
                return Ok(problem.reply());
            }
            Err(error)
        }
        Err(error) => Err(error),
    }
}

fn run(
    project: &Path,
    now_ms: Option<u64>,
    extended: bool,
    action: SessionAction,
) -> anyhow::Result<SessionReply> {
    use SessionAction::*;
    match action {
        Create { label } => {
            let r = create_session(project, label.as_deref(), now_ms)?;
            SessionReply::new(&r, format_create_text(&r), true)
        }
        List => {
            let r = list_sessions(project, now_ms)?;
            let mut reply = SessionReply::new(&r, format_list_text(&r), true)?;
            if extended {
                reply.json["locks"] =
                    json!(r.locks.iter().map(leases::wire_lock).collect::<Vec<_>>());
                for (i, session) in r.sessions.iter().enumerate() {
                    if let Some(closed) = session.closed_ms {
                        reply.json["sessions"][i]["closed_ms"] = json!(closed);
                        reply
                            .text
                            .push_str(&format!("\n{} closed at {closed}", session.id));
                    }
                }
                for grant in &r.locks {
                    reply.text.push_str(&format!(
                        "\n{} handle={} generation={}",
                        grant.target.name, grant.handle, grant.generation
                    ));
                }
            }
            Ok(reply)
        }
        Lock {
            command:
                LockAction::Acquire {
                    session,
                    target,
                    lease_ms,
                    operation_id,
                    strict,
                },
        } => {
            let (r, status) = acquire_indexed(
                project,
                &session,
                &target,
                lease_ms,
                operation_id.as_deref(),
                now_ms,
                strict,
                extended,
            )?;
            Ok(SessionReply::lock(&r, extended)?.with_index(&status, extended))
        }
        Close { session } => leases::close(project, &session, now_ms),
        Lock {
            command:
                LockAction::AcquireMany {
                    session,
                    targets,
                    lease_ms,
                    if_revision,
                },
        } => leases::acquire_many(
            project,
            &session,
            &targets,
            lease_ms,
            if_revision.as_deref(),
            now_ms,
        ),
        Lock {
            command:
                LockAction::Renew {
                    session,
                    handle,
                    generation,
                    lease_ms,
                },
        } => {
            let r = leases::change_grant(
                project,
                &session,
                &handle,
                generation,
                Some(lease_ms),
                now_ms,
            )?;
            SessionReply::lock(&r, true)
        }
        Lock {
            command:
                LockAction::Release {
                    session,
                    target,
                    handle,
                    generation,
                },
        } => {
            let r = match (handle, generation) {
                (Some(handle), Some(generation)) if target.is_empty() => {
                    leases::change_grant(project, &session, &handle, generation, None, now_ms)?
                }
                (None, None) if !target.is_empty() => {
                    release_lock(project, &session, &target, now_ms)?
                }
                _ => bail!("parameter 'handle' requires a generation and no target"),
            };
            SessionReply::lock(&r, extended)
        }
        Conflicts {
            plan,
            overlap_only,
            strict,
        } => {
            let root = session_root(project)?;
            let _reader = crate::project_root::session_reader(&root)?;
            let index = SessionIndex::read(&root, strict)?;
            let analysis = analyze_plan(&root, &plan, !overlap_only, now_ms, &index.symbols)?;
            let r = conflict_report(&plan, overlap_only, analysis);
            Ok(SessionReply::new(&r, format_conflicts_text(&r), r.ok)?
                .with_operations(&r.operations, extended)
                .with_conflicts(&r.conflicts, extended)
                .with_index(&index.status, extended))
        }
        Apply {
            plan,
            request_id,
            receipt,
            offline,
        } => publish::apply(project, &plan, &request_id, receipt, offline, now_ms),
        Activity { after, limit } => activity::activity(project, after, limit),
        Handover {
            plan,
            receipt,
            request_id,
        } => activity::handover(
            project,
            plan.as_deref(),
            receipt,
            request_id.as_deref(),
            now_ms,
        ),
        Recover => publish::recover(project),
        Plan {
            plan,
            offline,
            impact,
            groups,
            if_revision,
            limit,
        } => preview::command(
            project,
            &plan,
            offline,
            now_ms,
            preview::Options {
                limit: limit.or((impact || groups).then_some(impact::DEFAULT_LIMIT)),
                groups,
                if_revision,
            },
        ),
        Merge {
            plan,
            offline,
            strict,
        } => {
            let root = session_root(project)?;
            let _reader = crate::project_root::session_reader(&root)?;
            let index = SessionIndex::read(&root, strict)?;
            let analysis = analyze_plan(&root, &plan, true, now_ms, &index.symbols)?;
            let r = merge_report(&root, &plan, offline, analysis)?;
            Ok(SessionReply::new(&r, format_merge_text(&r), r.ok)?
                .with_operations(&r.operations, extended)
                .with_conflicts(&r.conflicts, extended)
                .with_index(&index.status, extended))
        }
    }
}
