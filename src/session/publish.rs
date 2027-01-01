//! Guarded publication is separate from standalone patch and session merge.
//! Never re-run a completed request against the sources that it just changed.
use super::*;
use preview::Receipt;
use serde_json::Value;

#[derive(Debug, Clone)]
pub enum ReceiptSource {
    File(PathBuf),
    Inline(Value),
}

impl std::str::FromStr for ReceiptSource {
    type Err = std::convert::Infallible;
    fn from_str(path: &str) -> Result<Self, Self::Err> {
        Ok(Self::File(path.into()))
    }
}

pub(super) fn parse(input: Option<ReceiptSource>) -> anyhow::Result<Receipt> {
    let invalid =
        |message: String| Problem::new("invalid_receipt", message, "preview_again", json!({}));
    let receipt = match input {
        None => {
            return Err(Problem::new(
                "missing_receipt",
                "supply the combined receipt returned by session plan",
                "preview_again",
                json!({}),
            )
            .into())
        }
        Some(ReceiptSource::File(file)) => {
            let bytes = fs::read(&file)
                .map_err(|e| invalid(format!("cannot read {}: {e}", file.display())))?;
            serde_json::from_slice(&bytes)
        }
        Some(ReceiptSource::Inline(value)) => serde_json::from_value(value),
    };
    Ok(receipt.map_err(|e| invalid(format!("invalid combined receipt: {e}")))?)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Published {
    #[serde(default)]
    pub fingerprints: Vec<String>,
    #[serde(default)]
    pub outputs: BTreeMap<String, String>,
    pub revision: String,
    pub files: Vec<String>,
    pub operations: Vec<plan::OperationKey>,
    pub applied_ms: u64,
}

impl Published {
    fn reply(&self, id: &str) -> anyhow::Result<SessionReply> {
        SessionReply::new(
            json!({
                "phase":SESSION_PHASE,"command":"apply","ok":true,"request_id":id,
                "revision":self.revision,"published":self.files,"completed_operations":self.operations,"applied_ms":self.applied_ms
            }),
            format!(
                "published {} file(s) for {id} at revision {}",
                self.files.len(),
                self.revision
            ),
            true,
        )
    }
}

fn changed(kind: &'static str, message: &str) -> Problem {
    Problem::new(kind, message, "preview_again", json!({}))
}

fn compare(expected: &Receipt, current: &Receipt) -> Result<(), Problem> {
    if expected == current {
        return Ok(());
    }
    if expected.compiler != current.compiler {
        return Err(changed(
            "compiler_changed",
            "the current compiler differs from the preview",
        ));
    }
    if expected.leases != current.leases {
        return Err(changed(
            "lease_changed",
            "the owner, handle, generation or expiry changed since review",
        ));
    }
    if expected.inputs != current.inputs || expected.context_revision != current.context_revision {
        let paths: BTreeSet<_> = expected
            .inputs
            .keys()
            .chain(current.inputs.keys())
            .filter(|p| expected.inputs.get(*p) != current.inputs.get(*p))
            .collect();
        return Err(Problem::new(
            "stale_revision",
            "the project's inputs have changed since review",
            "preview_again",
            json!({"paths":paths}),
        ));
    }
    Err(changed(
        "edits_changed",
        "edits or final outputs differ from the review",
    ))
}

pub(super) fn apply(
    project: &Path,
    path: &Path,
    id: &str,
    input: Option<ReceiptSource>,
    offline: bool,
    now_ms: Option<u64>,
) -> anyhow::Result<SessionReply> {
    let id = id.trim();
    if id.is_empty() {
        return Err(Problem::new(
            "invalid_request_id",
            "supply a nonempty request ID",
            "fix_request",
            json!({}),
        )
        .into());
    }
    let expected = parse(input)?;
    let root = session_root(project)?;
    if expected.project_root != display_path(&root) {
        return Err(changed(
            "other_project",
            "the review belongs to a different checkout",
        )
        .into());
    }
    if expected.protocol_version != client::EXTENDED || expected.offline != offline {
        return Err(changed(
            "different_options",
            "use the review's protocol and offline option",
        )
        .into());
    }
    let _writer = crate::project_root::publisher_guard(&root)?;
    let _registry = acquire_state_lock(&root)?;
    journal::recover(&root)?;
    let mut state = load_state(&root)?;
    let revision = plan::fingerprint(&expected)?;
    let plan = plan::normalize(&root, path)?;
    let unchanged = plan.conflicts.is_empty() && preview::operations(&plan) == expected.operations;
    if let Some(done) = state.completed.get(id) {
        if !unchanged || done.revision != revision {
            return Err(Problem::new(
                "request_reuse",
                "this request ID already names a different publication",
                "inspect_history",
                json!({"request_id":id,"revision":done.revision}),
            )
            .into());
        }
        return done.reply(id);
    }
    if !unchanged {
        return Err(Problem::new(
            "operations_changed",
            "the ordered operations or their preconditions differ from the review",
            "preview_again",
            json!({"conflicts":plan.conflicts}),
        )
        .into());
    }
    let keys: BTreeSet<_> = expected.operations.iter().map(|op| &op.key).collect();
    for (prior, done) in &state.completed {
        if let Some(key) = done.operations.iter().find(|key| keys.contains(key)) {
            return Err(Problem::new(
                "operation_published",
                "a reviewed operation has already been published",
                "inspect_history",
                json!({"key":key,"request_id":prior,"revision":done.revision}),
            )
            .into());
        }
    }
    let checked = preview::review(
        &root,
        path,
        plan,
        &state,
        offline,
        now_ms,
        preview::Options {
            limit: expected.impact.then_some(impact::DEFAULT_LIMIT),
            ..Default::default()
        },
    )?;
    let Some(current) = checked.receipt else {
        let result = checked.reply.json;
        let recovery = match result["conflicts"][0]["cause"]["recovery"].as_str() {
            Some("reacquire") => "reacquire",
            Some("repair_index") => "repair_index",
            Some("wait") => "wait",
            _ => "preview_again",
        };
        return Err(Problem::new("plan_rejected","the plan is no longer valid",recovery,
            json!({"conflicts":result["conflicts"],"diagnostics":result["diagnostics"],"error":result["error"]})).into());
    };
    compare(&expected, &current)?;
    let done = Published {
        fingerprints: current
            .operations
            .iter()
            .map(|op| op.fingerprint.clone())
            .collect(),
        outputs: current.outputs.clone(),
        revision,
        files: current.outputs.keys().cloned().collect(),
        operations: current.operations.iter().map(|o| o.key.clone()).collect(),
        applied_ms: now_ms.unwrap_or_else(current_time_ms),
    };
    let response = done.reply(id)?;
    activity::publication(&mut state, id, &done, checked.selectors)?;
    state.completed.insert(id.to_owned(), done);
    if let Err(err) = journal::publish(&root, id, &current, &checked.project, &state, now_ms) {
        if err.is::<Problem>() {
            return Err(err);
        }
        return Err(Problem::new(
            "publication_failed",
            format!("publication failed: {err:#}"),
            "inspect_project",
            json!({"request_id":id}),
        )
        .into());
    }
    Ok(response)
}

pub(super) fn recover(project: &Path) -> anyhow::Result<SessionReply> {
    let root = session_root(project)?;
    let _writer = crate::project_root::publisher_guard(&root)?;
    let _registry = acquire_state_lock(&root)?;
    let outcome = journal::recover(&root)?;
    SessionReply::new(
        json!({"phase":SESSION_PHASE,"command":"recover","ok":true,"outcome":outcome}),
        format!("session recovery: {outcome}"),
        true,
    )
}
