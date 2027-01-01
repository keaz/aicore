//! Normalize deliveries independently of the current source and registry.
//! A completed request can then be identified even after it has changed both.
use super::*;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    protocol_version: Option<String>,
    context_revision: Option<String>,
    operations: Vec<Delivery>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Delivery {
    session_id: String,
    operation_id: String,
    patch: String,
    #[serde(default)]
    depends_on: Vec<Dependency>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
enum Dependency {
    Short(String),
    Qualified(OperationKey),
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
pub(super) struct OperationKey {
    pub session_id: String,
    pub operation_id: String,
}

impl OperationKey {
    fn new(session: &str, operation: &str) -> Self {
        Self {
            session_id: session.trim().into(),
            operation_id: operation.trim().into(),
        }
    }
}

impl PlannedOperation {
    pub(super) fn key(&self) -> OperationKey {
        OperationKey::new(&self.session_id, &self.operation_id)
    }
}

pub(super) fn fingerprint(value: &impl Serialize) -> anyhow::Result<String> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(value)?)))
}

pub(super) fn conflict(key: &OperationKey, patch: &str, cause: Problem) -> SessionConflictEntry {
    SessionConflictEntry {
        kind: cause.kind.into(),
        symbol: None,
        sessions: vec![key.session_id.clone()],
        operation_ids: vec![key.operation_id.clone()],
        patches: vec![patch.into()],
        message: cause.message.clone(),
        cause: Some(cause),
    }
}

fn prerequisites(
    item: &Delivery,
    key: &OperationKey,
    keys: &BTreeSet<OperationKey>,
) -> Result<Vec<OperationKey>, Problem> {
    let mut prerequisites = BTreeSet::new();
    for edge in &item.depends_on {
        let matches: Vec<_> = match edge {
            Dependency::Short(id) => keys
                .iter()
                .filter(|k| k.operation_id == id.trim())
                .collect(),
            Dependency::Qualified(k) => keys
                .get(&OperationKey::new(&k.session_id, &k.operation_id))
                .into_iter()
                .collect(),
        };
        let (kind, message) = match matches.as_slice() {
            [target] if *target != key => {
                prerequisites.insert((*target).clone());
                continue;
            }
            [_] => ("self_dependency", "an operation cannot depend on itself"),
            [] => ("missing_dependency", "no operation matches this dependency"),
            _ => (
                "ambiguous_dependency",
                "qualify the dependency with its session ID",
            ),
        };
        return Err(Problem::new(
            kind,
            message,
            "fix_plan",
            json!({"chain":[key,edge],"candidates":matches}),
        ));
    }
    Ok(prerequisites.into_iter().collect())
}

pub(super) fn normalize(root: &Path, path: &Path) -> anyhow::Result<PlanAnalysis> {
    let bytes = fs::read(path).map_err(|e| {
        Problem::new(
            "invalid_plan",
            format!("cannot read {}: {e}", path.display()),
            "fix_plan",
            json!({}),
        )
    })?;
    let plan: Document = serde_json::from_slice(&bytes).map_err(|e| {
        Problem::new(
            "invalid_plan",
            format!("cannot parse {}: {e}", path.display()),
            "fix_plan",
            json!({}),
        )
    })?;
    if plan.operations.is_empty() {
        return Err(Problem::new(
            "invalid_plan",
            "session plan must contain at least one operation",
            "fix_plan",
            json!({}),
        )
        .into());
    }
    let extended = plan.protocol_version.as_deref() == Some(client::EXTENDED);
    if !extended
        && (plan.protocol_version.as_deref().is_some_and(|v| v != "1.0")
            || plan.context_revision.is_some()
            || plan
                .operations
                .iter()
                .any(|item| !item.depends_on.is_empty()))
    {
        return Err(Problem::new(
            "plan_version",
            "dependencies and context revisions require plan protocol_version 1.2",
            "fix_plan",
            json!({"version":plan.protocol_version}),
        )
        .into());
    }
    let keys = plan
        .operations
        .iter()
        .map(|item| OperationKey::new(&item.session_id, &item.operation_id))
        .collect::<BTreeSet<_>>();
    let mut first = BTreeMap::<OperationKey, usize>::new();
    let mut operations = Vec::<PlannedOperation>::new();
    let mut conflicts = Vec::new();
    for (ordinal, item) in plan.operations.iter().enumerate() {
        let key = OperationKey::new(&item.session_id, &item.operation_id);
        let patch = resolve_support_path(root, &item.patch);
        let display = display_path(&patch);
        if key.session_id.is_empty() || key.operation_id.is_empty() {
            conflicts.push(conflict(
                &key,
                &display,
                Problem::new(
                    "invalid_operation",
                    "session plan entries require non-empty session_id and operation_id",
                    "fix_plan",
                    json!({"entry":ordinal}),
                ),
            ));
            continue;
        }
        let dependencies = match prerequisites(item, &key, &keys) {
            Ok(result) => result,
            Err(e) => {
                conflicts.push(conflict(&key, &display, e));
                continue;
            }
        };
        let document = match patch_protocol::read_patch_document(&patch) {
            Ok(doc) => doc,
            Err(e) => {
                conflicts.push(conflict(
                    &key,
                    &display,
                    Problem::new(
                        "patch_document",
                        format!("{e:#}"),
                        "fix_document",
                        json!({"entry":ordinal}),
                    ),
                ));
                continue;
            }
        };
        let digest = fingerprint(&(&document, &dependencies, &plan.context_revision))?;
        if let Some(previous) = first.get(&key) {
            let original = &operations[*previous];
            if original.fingerprint != digest {
                let mut error = conflict(
                    &key,
                    &display,
                    Problem::new(
                        "operation_reuse",
                        "operation ID reused with a different edit or precondition",
                        "use_new_id",
                        json!({"key":key,"entries":[{"index":original.ordinal,"fingerprint":original.fingerprint,"patch":original.patch_display},
                        {"index":ordinal,"fingerprint":digest,"patch":display}]}),
                    ),
                );
                error.patches.insert(0, original.patch_display.clone());
                conflicts.push(error);
            }
            continue;
        }
        first.insert(key.clone(), operations.len());
        operations.push(PlannedOperation {
            session_id: key.session_id,
            operation_id: key.operation_id,
            ordinal,
            patch_display: display,
            document,
            dependencies,
            fingerprint: digest,
            symbols: Vec::new(),
        });
    }
    // A missing node (including an invalid delivery) cannot be used to order
    // another operation. No partial graph is ever sent to the patch engine.
    if conflicts.is_empty() {
        match schedule(&operations, &first) {
            Ok(order) => {
                let mut items: Vec<_> = operations.into_iter().map(Some).collect();
                operations = order
                    .into_iter()
                    .map(|i| items[i].take().expect("scheduled once"))
                    .collect();
            }
            Err(err) => conflicts.push(*err),
        }
    }
    Ok(PlanAnalysis {
        context_revision: plan.context_revision,
        operations,
        conflicts,
    })
}

/// Kahn's algorithm, with the original first-delivery position as the only
/// tie breaker. Following a remaining prerequisite finds an actual cycle,
/// skipping any tail of operations that merely depend on it.
fn schedule(
    ops: &[PlannedOperation],
    positions: &BTreeMap<OperationKey, usize>,
) -> Result<Vec<usize>, Box<SessionConflictEntry>> {
    let mut ready = BTreeSet::new();
    let mut counts = Vec::new();
    let mut successors = vec![Vec::new(); ops.len()];
    for (i, op) in ops.iter().enumerate() {
        counts.push(op.dependencies.len());
        if op.dependencies.is_empty() {
            ready.insert(i);
        }
        for key in &op.dependencies {
            successors[positions[key]].push(i);
        }
    }
    let mut order = Vec::new();
    while let Some(i) = ready.pop_first() {
        order.push(i);
        for &next in &successors[i] {
            counts[next] -= 1;
            if counts[next] == 0 {
                ready.insert(next);
            }
        }
    }
    if let Some(mut i) = counts.iter().position(|n| *n > 0) {
        let mut path = Vec::new();
        let mut visited = BTreeMap::new();
        loop {
            let op = &ops[i];
            if let Some(start) = visited.insert(i, path.len()) {
                path.push(op.key());
                let cycle = &path[start..];
                let mut err = conflict(
                    &op.key(),
                    &op.patch_display,
                    Problem::new(
                        "dependency_cycle",
                        "remove a cycle in the prerequisites",
                        "fix_plan",
                        json!({"chain":cycle}),
                    ),
                );
                err.operation_ids = cycle.iter().map(|k| k.operation_id.clone()).collect();
                err.sessions = cycle.iter().map(|k| k.session_id.clone()).collect();
                return Err(Box::new(err));
            }
            path.push(op.key());
            i = op
                .dependencies
                .iter()
                .map(|k| positions[k])
                .find(|j| counts[*j] > 0)
                .expect("remaining prerequisite");
        }
    }
    Ok(order)
}

pub(super) fn sequenced(ops: &[PlannedOperation], edits: &[&PlannedOperation]) -> bool {
    // Checking consecutive pairs is sufficient in a topological order.
    let by_key: BTreeMap<_, _> = ops.iter().map(|op| (op.key(), op)).collect();
    edits.windows(2).all(|pair| {
        let prior = pair[0].key();
        let mut pending = pair[1].dependencies.iter().collect::<Vec<_>>();
        let mut seen = BTreeSet::new();
        while let Some(key) = pending.pop() {
            if key == &prior {
                return true;
            }
            if seen.insert(key) {
                if let Some(op) = by_key.get(key) {
                    pending.extend(&op.dependencies);
                }
            }
        }
        false
    })
}
