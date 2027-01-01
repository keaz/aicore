//! The registry issues one monotonic generation for each new or renewed grant.
//! A handle survives renewal but never a release, expiry or reclaim.

use super::*;

impl SessionState {
    pub(super) fn issue_generation(&mut self) -> anyhow::Result<u64> {
        let next = self.next_generation;
        self.next_generation = next.checked_add(1).context("lease generations exhausted")?;
        Ok(next)
    }

    pub(super) fn upgrade_leases(&mut self) -> anyhow::Result<()> {
        if self.schema_version == 2 {
            sort_locks(&mut self.locks);
            self.next_generation = 1;
            for i in 0..self.locks.len() {
                let generation = self.issue_generation()?;
                self.locks[i].handle = handle(generation);
                self.locks[i].generation = generation;
                self.locks[i].requires_handle = false;
            }
            self.schema_version = 3;
        }
        if matches!(self.schema_version, 3 | 4) {
            self.schema_version = SESSION_SCHEMA_VERSION;
        }
        if self.schema_version != SESSION_SCHEMA_VERSION {
            return Ok(());
        }
        let mut handles = BTreeSet::new();
        let mut keys = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for session in &self.sessions {
            if !ids.insert(&session.id)
                || session.id == format!("sess-{:04}", self.next_session_seq)
            {
                bail!("duplicate session identity in registry. Back up state and reconcile owners");
            }
        }
        let active: BTreeSet<_> = self
            .sessions
            .iter()
            .filter(|session| session.closed_ms.is_none())
            .map(|session| &session.id)
            .collect();
        if self.next_generation == 0
            || self.locks.iter().any(|lock| {
                lock.generation == 0
                    || lock.generation >= self.next_generation
                    || lock.handle.is_empty()
                    || !handles.insert(&lock.handle)
                    || !keys.insert(&lock.target.key)
                    || !active.contains(&lock.session_id)
            })
        {
            bail!("inconsistent session grants. Back up state and reconcile owners");
        }
        Ok(())
    }
}

pub(super) fn handle(generation: u64) -> String {
    format!("lease-{generation:016x}")
}

pub(super) fn expiry(now: u64, lease_ms: u64) -> anyhow::Result<u64> {
    now.checked_add(lease_ms)
        .filter(|end| *end > now)
        .ok_or_else(|| {
            Problem::new(
                "invalid_duration",
                "lease duration must be positive and fit the clock",
                "fix_duration",
                json!({"lease_ms":lease_ms,"now_ms":now}),
            )
            .into()
        })
}

pub(super) fn change_grant(
    project: &Path,
    session: &str,
    handle: &str,
    generation: u64,
    duration: Option<u64>,
    now_ms: Option<u64>,
) -> anyhow::Result<SessionLockResponse> {
    let root = session_root(project)?;
    with_state_mut(&root, now_ms, |state| {
        ensure_session_exists(state, session)?;
        let now = now_ms.unwrap_or_else(current_time_ms);
        let i = state
            .locks
            .iter()
            .position(|l| l.handle == handle)
            .ok_or_else(|| {
                Problem::new(
                    "unknown_handle",
                    "this grant was released or reclaimed",
                    "list_leases",
                    json!({"handle":handle}),
                )
            })?;
        let lock = &state.locks[i];
        let info = json!({"owner":lock.session_id,"handle":lock.handle,"generation":lock.generation,"expires_ms":lock.expires_ms});
        if lock.session_id != session {
            return Err(Problem::new(
                "lock_ownership",
                "only the owner can change this grant",
                "wait",
                info,
            )
            .into());
        }
        if lock.generation != generation {
            return Err(Problem::new(
                "stale_generation",
                "the grant has changed",
                "list_leases",
                info,
            )
            .into());
        }
        let (action, lock) = if let Some(duration) = duration {
            if lock_is_expired(lock, now) {
                return Err(Problem::new(
                    "lock_expired",
                    "an expired grant cannot be renewed",
                    "reacquire",
                    info,
                )
                .into());
            }
            let expires = expiry(now, duration)?;
            let next = state.issue_generation()?;
            let lock = &mut state.locks[i];
            lock.generation = next;
            lock.expires_ms = expires;
            lock.requires_handle = true;
            ("renew", lock.clone())
        } else {
            ("release", state.locks.remove(i))
        };
        Ok(SessionLockResponse {
            protocol_version: client::EXTENDED.into(),
            phase: SESSION_PHASE.into(),
            command: "lock".into(),
            action: action.into(),
            ok: true,
            session_id: session.into(),
            target: lock.target.clone(),
            lock: Some(lock_view(&lock, now)),
            denied_by: None,
            reclaimed_from: None,
            message: if duration.is_some() {
                "lock renewed"
            } else {
                "lock released"
            }
            .into(),
        })
    })
}

pub(super) fn close(
    project: &Path,
    session: &str,
    now_ms: Option<u64>,
) -> anyhow::Result<SessionReply> {
    let root = session_root(project)?;
    with_state_mut(&root, now_ms, |state| {
        let owner = state
            .sessions
            .iter_mut()
            .find(|s| s.id == session)
            .ok_or_else(|| {
                Problem::new(
                    "unknown_session",
                    "cannot close an unknown session",
                    "list_sessions",
                    json!({"session_id":session}),
                )
            })?;
        let already_closed = owner.closed_ms.is_some();
        let when = *owner
            .closed_ms
            .get_or_insert_with(|| now_ms.unwrap_or_else(current_time_ms));
        let before = state.locks.len();
        state.locks.retain(|lock| lock.session_id != session);
        let released = before - state.locks.len();
        SessionReply::new(
            json!({"phase":SESSION_PHASE,"command":"close","ok":true,"session_id":session,
            "closed_ms":when,"already_closed":already_closed,"released":released}),
            format!("closed {session} at {when}. Released {released} grant(s)"),
            true,
        )
    })
}

pub(super) fn wire_lock(lock: &SessionLockView) -> serde_json::Value {
    let mut value = json!(lock);
    value["handle"] = json!(lock.handle);
    value["generation"] = json!(lock.generation);
    value
}

pub(super) fn project_inputs(root: &Path) -> anyhow::Result<BTreeSet<PathBuf>> {
    let mut paths = crate::package_workflow::package_files(root);
    crate::package_workflow::collect_project_sources(root, &mut paths)?;
    Ok(paths.into_iter().collect())
}

/// Build one candidate set under the writer lock. We don't touch the registry
/// until every selector is resolved and every live owner has been checked.
pub(super) fn acquire_many(
    project: &Path,
    session: &str,
    selectors: &[String],
    lease_ms: u64,
    if_revision: Option<&str>,
    now_ms: Option<u64>,
) -> anyhow::Result<SessionReply> {
    if selectors.is_empty() {
        return Err(Problem::new(
            "empty_targets",
            "provide at least one selector",
            "select_symbols",
            json!({}),
        )
        .into());
    }
    let root = session_root(project)?;
    with_state_mut(&root, now_ms, |state| {
        ensure_session_exists(state, session)?;
        let revision = crate::context_query::revision_of(project_inputs(&root)?);
        let index = SessionIndex::read(&root, true)?;
        let mut targets = BTreeMap::new();
        let mut blockers = Vec::new();
        for selector in selectors.iter().collect::<BTreeSet<_>>() {
            match parse_target_selector(std::slice::from_ref(selector))
                .and_then(|sel| select_cli_target(&root, &index.symbols, &sel))
            {
                Ok(target) => {
                    targets.insert(target.key.clone(), target);
                }
                Err(err) => {
                    let mut cause = err
                        .downcast::<Problem>()
                        .unwrap_or_else(|e| Problem::invalid_target(e.to_string()));
                    cause.details["selector"] = json!(selector);
                    blockers.push(cause);
                }
            }
        }
        let checked = crate::context_query::revision_of(project_inputs(&root)?);
        if revision != checked || if_revision.is_some_and(|expected| expected != revision) {
            blockers.push(Problem::new(
                "stale_revision",
                "the project changed since selection",
                "refresh_index",
                json!({"expected":if_revision.unwrap_or(&revision),"current":checked}),
            ));
        }
        let now = now_ms.unwrap_or_else(current_time_ms);
        expiry(now, lease_ms)?;
        for grant in &state.locks {
            if targets.contains_key(&grant.target.key)
                && grant.session_id != session
                && !lock_is_expired(grant, now)
            {
                blockers.push(Problem::new("lock_ownership",format!("{} is held by {}",grant.target.name,grant.session_id),
                    "wait",json!({"owner":grant.session_id,"expires_ms":grant.expires_ms,"target":targets[&grant.target.key]})));
            }
        }
        let mut lines = Vec::new();
        let mut grants = Vec::new();
        if blockers.is_empty() {
            for target in targets.into_values() {
                let grant = grant_lock(state, session, target, lease_ms, None, now, true)?;
                anyhow::ensure!(grant.ok, "grant changed during set acquisition");
                let lock = grant.lock.context("missing grant after acquisition")?;
                lines.push(format!(
                    "{} handle={} generation={} expires={}",
                    lock.target.name, lock.handle, lock.generation, lock.expires_ms
                ));
                grants.push(wire_lock(&lock));
            }
        } else {
            lines.extend(
                blockers
                    .iter()
                    .map(|e| format!("{} ({})", e.message, e.recovery)),
            );
        }
        let ok = blockers.is_empty();
        SessionReply::new(
            json!({"phase":SESSION_PHASE,"command":"acquire_many","session_id":session,"ok":ok,
                "revision":revision,"index":index.status,"locks":grants,"blockers":blockers}),
            lines.join("\n"),
            ok,
        )
    })
}
