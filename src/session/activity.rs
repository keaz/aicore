//! Local commit history. Sequence numbers order mutations even if the
//! wall clock moves backwards. Nothing in this log authenticates an agent.
use super::*;
use plan::OperationKey;
use std::collections::VecDeque;

const RETENTION: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Create,
    Acquire,
    Renew,
    Release,
    Reclaim,
    Close,
    Apply,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Grant {
    handle: String,
    generation: u64,
    expires_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Event {
    pub sequence: u64,
    kind: Kind,
    time_ms: u64,
    sessions: Vec<String>,
    selectors: Vec<String>,
    operation_refs: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_ref: Option<String>,
    revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    grant: Option<Grant>,
}

/// Never copy client labels, request IDs, arbitrary operation IDs, paths or
/// patch text into history. A client can join references against handover.
fn operation_ref(key: &OperationKey) -> String {
    preview::digest(format!("{}\0{}", key.session_id, key.operation_id).as_bytes())
}

fn request_ref(id: &str) -> String {
    preview::digest(id.as_bytes())
}

pub(super) fn selector(symbol: &SessionSymbol) -> String {
    if symbol.kind == "file" || symbol.name.contains(['/', '\\']) {
        return format!("file#{}", preview::digest(symbol.key.as_bytes()));
    }
    // The 1.0 symbol shape has no owner field. The registry key stores it
    // separately from the impl header, which may include generic arguments.
    let declaration = symbol
        .key
        .strip_prefix("decl:")
        .and_then(|key| serde_json::from_str::<serde_json::Value>(key).ok());
    let owner = declaration.as_ref().and_then(|fields| fields[4].as_str());
    let name = match owner {
        Some(owner) if !owner.contains(['/', '\\']) => format!("{owner}::{}", symbol.name),
        _ => symbol.name.clone(),
    };
    let qualified = match &symbol.module {
        Some(module) => format!("{module}.{name}"),
        None => name,
    };
    format!("{} {qualified}", symbol.kind)
}

impl Event {
    fn new(kind: Kind, session: &str, time_ms: u64, revision: &str) -> Self {
        Self {
            sequence: 0,
            kind,
            time_ms,
            sessions: vec![session.into()],
            selectors: Vec::new(),
            operation_refs: Vec::new(),
            request_ref: None,
            revision: revision.into(),
            grant: None,
        }
    }

    fn lease(kind: Kind, lock: &StoredLock, time_ms: u64, revision: &str) -> Self {
        let mut event = Self::new(kind, &lock.session_id, time_ms, revision);
        event.selectors.push(selector(&lock.target));
        if let Some(id) = &lock.operation_id {
            event.operation_refs.push(operation_ref(&OperationKey {
                session_id: lock.session_id.clone(),
                operation_id: id.clone(),
            }));
        }
        event.grant = Some(Grant {
            handle: lock.handle.clone(),
            generation: lock.generation,
            expires_ms: lock.expires_ms,
        });
        event
    }
}

pub(super) fn cursor(events: &VecDeque<Event>) -> u64 {
    events.back().map_or(0, |e| e.sequence)
}

fn record(log: &mut VecDeque<Event>, mut event: Event) -> anyhow::Result<()> {
    event.sequence = cursor(log)
        .checked_add(1)
        .context("activity sequence exhausted")?;
    log.push_back(event);
    while log.len() > RETENTION {
        log.pop_front();
    }
    Ok(())
}

pub(super) fn transitions(
    old: &SessionState,
    state: &mut SessionState,
    now: u64,
) -> anyhow::Result<()> {
    let sessions: Vec<_> = state
        .sessions
        .iter()
        .map(|s| (&s.id, s.closed_ms))
        .collect();
    let grants: Vec<_> = state
        .locks
        .iter()
        .map(|l| (&l.target.key, &l.session_id, l.generation, l.expires_ms))
        .collect();
    let revision = plan::fingerprint(&(
        state.next_session_seq,
        state.next_generation,
        sessions,
        grants,
    ))?;
    // Compare by identity, preserving registry order for the event stream.
    let active: BTreeSet<_> = state.locks.iter().map(|lock| &lock.target.key).collect();
    let prior_grants: BTreeMap<_, _> = old
        .locks
        .iter()
        .map(|lock| (&lock.target.key, lock))
        .collect();
    let prior_sessions: BTreeMap<_, _> = old.sessions.iter().map(|s| (&s.id, s)).collect();
    for lock in &old.locks {
        if !active.contains(&lock.target.key) {
            record(
                &mut state.history,
                Event::lease(Kind::Release, lock, now, &revision),
            )?;
        }
    }
    for lock in &state.locks {
        let previous = prior_grants.get(&lock.target.key).copied();
        let kind = match previous {
            None => Kind::Acquire,
            Some(p) if p.generation == lock.generation => continue,
            Some(p) if p.session_id == lock.session_id && !lock_is_expired(p, now) => Kind::Renew,
            Some(_) => Kind::Reclaim,
        };
        let mut event = Event::lease(kind, lock, now, &revision);
        if let Some(p) = previous.filter(|p| p.session_id != lock.session_id) {
            event.sessions.push(p.session_id.clone());
        }
        record(&mut state.history, event)?;
    }
    for session in &state.sessions {
        let prior = prior_sessions.get(&session.id);
        let kind = match prior {
            None => Kind::Create,
            Some(s) if s.closed_ms != session.closed_ms => Kind::Close,
            Some(_) => continue,
        };
        record(
            &mut state.history,
            Event::new(kind, &session.id, now, &revision),
        )?;
    }
    Ok(())
}

pub(super) fn publication(
    state: &mut SessionState,
    id: &str,
    done: &publish::Published,
    selectors: Vec<String>,
) -> anyhow::Result<()> {
    record(
        &mut state.history,
        Event {
            sequence: 0,
            kind: Kind::Apply,
            time_ms: done.applied_ms,
            sessions: done
                .operations
                .iter()
                .map(|k| k.session_id.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
            selectors,
            operation_refs: done.operations.iter().map(operation_ref).collect(),
            request_ref: Some(request_ref(id)),
            revision: done.revision.clone(),
            grant: None,
        },
    )
}

pub(super) fn activity(project: &Path, after: u64, limit: usize) -> anyhow::Result<SessionReply> {
    let root = session_root(project)?;
    let _reader = crate::project_root::session_reader(&root)?;
    let state = load_state(&root)?;
    let history = &state.history;
    let latest = cursor(history);
    if limit == 0 || after > latest {
        return Err(Problem::new(
            "invalid_cursor",
            "use a positive limit and a cursor from this registry",
            "read_history",
            json!({"latest":latest}),
        )
        .into());
    }
    let first = history.front().map_or(0, |e| e.sequence);
    let gap = after.saturating_add(1) < first;
    let events: Vec<_> = history
        .iter()
        .filter(|e| e.sequence > after)
        .take(limit)
        .collect();
    let next = events.last().map_or(after, |e| e.sequence);
    let mut text = format!("activity through {next} of {latest}");
    if gap {
        text.push_str(&format!("\nHistory gap. Earliest retained event: {first}"));
    }
    for event in &events {
        text.push_str(&format!(
            "\n{} {:?} {} {}",
            event.sequence,
            event.kind,
            event.sessions.join(", "),
            event.selectors.join(", ")
        ));
    }
    SessionReply::new(
        json!({"phase":SESSION_PHASE,"command":"activity","ok":true,"events":events,"gap":gap,
        "next_cursor":next,"earliest":first,"latest":latest,"has_more":next<latest,"retention":RETENTION}),
        text,
        true,
    )
}

/// Separate the lasting publication ledger from the bounded activity stream.
/// The caller may ask about an old request even if its plan files are gone.
pub(super) fn handover(
    project: &Path,
    path: Option<&Path>,
    input: Option<ReceiptSource>,
    request: Option<&str>,
    now_ms: Option<u64>,
) -> anyhow::Result<SessionReply> {
    let root = session_root(project)?;
    let _reader = crate::project_root::session_reader(&root)?;
    let state = load_state(&root)?;
    let now = now_ms.unwrap_or_else(current_time_ms);
    let expected = input.map(|input| publish::parse(Some(input))).transpose()?;
    let prior = expected.as_ref().map(plan::fingerprint).transpose()?;
    let request = request.map(str::trim);
    let request_status = match request {
        None => "unspecified",
        Some(id) if state.completed.contains_key(id) => "published",
        Some(_) => "unrecorded",
    };
    let mut completed = Vec::new();
    let mut finished = BTreeMap::new();
    let mut published_review = false;
    for (id, done) in &state.completed {
        let mut keys = Vec::new();
        for (i, key) in done.operations.iter().enumerate() {
            let fingerprint = done.fingerprints.get(i);
            finished.insert(key, (fingerprint, &done.revision));
            keys.push(json!({"key":key,"operation_ref":operation_ref(key)}));
        }
        if request.is_some_and(|requested| requested != id) {
            continue;
        }
        published_review |= prior.as_ref() == Some(&done.revision);
        let outputs_match = if done.outputs.is_empty() {
            None
        } else {
            Some(done.outputs.iter().all(|(file, hash)| {
                let path = root.join(file);
                preview::validate_path(&root, &path).is_ok()
                    && preview::file_digest(&path).ok().flatten().as_ref() == Some(hash)
            }))
        };
        completed.push(
            json!({"request_ref":request_ref(id),"operations":keys,"files":done.files,
            "applied_ms":done.applied_ms,"revision":done.revision,"outputs_match":outputs_match}),
        );
    }

    let mut review_status = match (&prior, published_review) {
        (_, true) => "published",
        (None, false) => "none",
        _ => "unverified",
    };
    let mut current = None;
    let mut tasks = Vec::new();
    let mut remaining = Vec::new();
    let mut blockers = Vec::new();
    let closed: BTreeSet<_> = state
        .sessions
        .iter()
        .filter(|s| s.closed_ms.is_some())
        .map(|s| s.id.clone())
        .collect();
    if let Some(path) = path {
        let plan = plan::normalize(&root, path)?;
        // Revalidate a proposal against today's generations without issuing a
        // receipt or persisting a preview. Applied keys are never proposed again.
        if plan
            .operations
            .iter()
            .all(|op| !finished.contains_key(&op.key()))
        {
            let options = preview::Options {
                limit: expected
                    .as_ref()
                    .filter(|r| r.impact)
                    .map(|_| impact::DEFAULT_LIMIT),
                ..Default::default()
            };
            let checked = preview::review(
                &root,
                path,
                plan.clone(),
                &state,
                expected.as_ref().is_some_and(|r| r.offline),
                now_ms,
                options,
            )?;
            current = checked
                .receipt
                .as_ref()
                .map(plan::fingerprint)
                .transpose()?;
            if let Some(conflicts) = checked.reply.json["conflicts"].as_array() {
                blockers.extend(conflicts.iter().map(|c| c["cause"].clone()));
            }
            if let Some(error) = checked.reply.json.get("error") {
                blockers.push(error.clone());
            }
            if prior.is_some() && !published_review {
                review_status = if current == prior {
                    "validated"
                } else {
                    "stale"
                };
            }
        } else {
            blockers.extend(plan.conflicts.iter().map(|c| json!(c.problem())));
            if prior.is_some() && !published_review {
                review_status = "stale";
            }
        }
        for op in &plan.operations {
            let key = op.key();
            let done = finished.get(&key);
            let (status, action) = match done {
                Some((Some(fingerprint), _)) if *fingerprint != &op.fingerprint => {
                    ("key_reused", "choose_new_id")
                }
                Some((None, _)) => ("recorded", "verify_content"),
                Some(_) => ("applied", "inspect_result"),
                None if closed.contains(&op.session_id) => ("abandoned", "create_session"),
                None if review_status == "validated" => ("validated", "confirm_ownership"),
                None => ("proposed", "acquire_and_review"),
            };
            if !matches!(status, "applied" | "recorded") {
                remaining.push(key.clone());
            }
            tasks.push(
                json!({"key":key,"operation_ref":operation_ref(&key),"depends_on":op.dependencies,
                "status":status,"next_action":action,"published_revision":done.map(|(_,rev)|rev)}),
            );
        }
    }
    let active: Vec<_> = state
        .locks
        .iter()
        .filter(|lock| !lock_is_expired(lock, now))
        .map(|lock| leases::wire_lock(&lock_view(lock, now)))
        .collect();
    let text = format!(
        "handover: {} publication(s), {} remaining operations, {} active grants. Review: {review_status}",
        completed.len(), remaining.len(), active.len()
    );
    SessionReply::new(
        json!({"phase":SESSION_PHASE,"command":"handover","ok":true,
        "latest":cursor(&state.history),"review_status":review_status,"reviewed_revision":prior,"current_revision":current,
        "request_status":request_status,"completed":completed,"tasks":tasks,"remaining":remaining,"locks":active,
        "closed_sessions":closed,"blockers":blockers}),
        text,
        true,
    )
}
