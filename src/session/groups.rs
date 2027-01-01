//! Scheduling stays in the client. These are preparation suggestions for one
//! checked revision. No suggestion changes the plan or grants ownership.
use super::*;
use plan::OperationKey;
use serde_json::Value;

#[derive(Serialize)]
struct Reason {
    kind: String,
    operations: Vec<OperationKey>,
    selectors: Vec<String>,
    details: Value,
}

#[derive(Serialize)]
struct Task {
    key: OperationKey,
    depends_on: Vec<OperationKey>,
    selectors: Vec<String>,
}

#[derive(Serialize)]
struct Group {
    stage: usize,
    status: &'static str,
    tasks: Vec<Task>,
}

#[derive(Serialize)]
pub(super) struct Suggestions<'a> {
    revision: &'a str,
    complete: bool,
    groups: Vec<Group>,
    blockers: Vec<Reason>,
    coordination: Vec<Reason>,
    unknowns: &'a BTreeSet<impact::Unknown>,
}

impl Suggestions<'_> {
    pub(super) fn describe(&self, text: &mut String) {
        for group in &self.groups {
            let assignments = group
                .tasks
                .iter()
                .map(|task| format!("{}/{}", task.key.session_id, task.key.operation_id))
                .collect::<Vec<_>>();
            text.push_str(&format!(
                "\n{} group {}: {}",
                group.status,
                group.stage + 1,
                assignments.join(", ")
            ));
        }
        if self.groups.is_empty() {
            text.push_str("\nNo preparation groups are ready");
        }
        for (label, reasons) in [
            ("blocked", &self.blockers),
            ("coordinate", &self.coordination),
        ] {
            for reason in reasons {
                text.push_str(&format!("\n{label}: {}", reason.kind));
                if !reason.selectors.is_empty() {
                    text.push_str(&format!(" ({})", reason.selectors.join(", ")));
                }
            }
        }
    }
}

fn blocker(plan: &PlanAnalysis, conflict: &SessionConflictEntry) -> Reason {
    let participants: Vec<_> = plan
        .operations
        .iter()
        .filter(|op| {
            conflict.sessions.contains(&op.session_id)
                && conflict.operation_ids.contains(&op.operation_id)
                && (conflict.patches.is_empty() || conflict.patches.contains(&op.patch_display))
        })
        .collect();
    let cause = conflict.problem();
    let kind = match cause.kind {
        "symbol_overlap" if conflict.symbol.as_ref().is_some_and(|s| s.synthetic) => {
            "duplicate_declaration"
        }
        "symbol_overlap"
            if participants.iter().any(|op| {
                op.symbols
                    .iter()
                    .any(|s| matches!(s.kind.as_str(), "impl" | "trait"))
            }) =>
        {
            "enclosing_member"
        }
        "lock_ownership" => "foreign_owner",
        other => other,
    };
    let selectors = conflict.symbol.iter().map(|sym| sym.key.clone()).collect();
    Reason {
        kind: kind.into(),
        operations: participants.iter().map(|op| op.key()).collect(),
        selectors,
        details: cause.details,
    }
}

pub(super) fn suggest<'a>(
    plan: &PlanAnalysis,
    report: &SessionMergeResponse,
    impact: &'a impact::Report,
    stale: Option<&Problem>,
) -> Suggestions<'a> {
    let mut out = Suggestions {
        revision: &impact.revision,
        complete: impact.complete && stale.is_none(),
        groups: Vec::new(),
        blockers: report.conflicts.iter().map(|c| blocker(plan, c)).collect(),
        coordination: Vec::new(),
        unknowns: &impact.unknowns,
    };
    if let Some(reason) = stale {
        out.blockers.push(Reason {
            kind: reason.kind.into(),
            operations: Vec::new(),
            selectors: Vec::new(),
            details: reason.details.clone(),
        });
    }
    let mut prerequisites: BTreeMap<_, BTreeSet<_>> = plan
        .operations
        .iter()
        .map(|op| (op.key(), op.dependencies.iter().cloned().collect()))
        .collect();
    let mut edited = BTreeMap::<&str, BTreeSet<OperationKey>>::new();
    let mut shared = BTreeMap::<&str, BTreeSet<OperationKey>>::new();
    let mut selectors = BTreeMap::<OperationKey, BTreeSet<String>>::new();
    for finding in &impact.findings {
        let change = &finding.change;
        edited
            .entry(&change.selector)
            .or_default()
            .insert(change.key.clone());
        selectors
            .entry(change.key.clone())
            .or_default()
            .insert(change.selector.clone());
        for caller in finding.callers.iter().filter(|c| c.distance == 1) {
            shared
                .entry(&caller.selector)
                .or_default()
                .insert(change.key.clone());
        }
    }
    for finding in &impact.findings {
        let change = &finding.change;
        if !change.signature_changed && !change.contract_changed && !change.effects_changed {
            continue;
        }
        for caller in finding.callers.iter().filter(|c| c.distance == 1) {
            let mut operations = vec![change.key.clone()];
            for dependent in edited.get(caller.selector.as_str()).into_iter().flatten() {
                if dependent != &change.key {
                    prerequisites
                        .entry(dependent.clone())
                        .or_default()
                        .insert(change.key.clone());
                    operations.push(dependent.clone());
                }
            }
            out.coordination.push(Reason {
                kind: if change.signature_changed {
                    "signature_caller"
                } else {
                    "contract_caller"
                }
                .into(),
                operations,
                selectors: vec![change.selector.clone(), caller.selector.clone()],
                details: json!({"file":caller.file}),
            });
        }
    }
    for (caller, keys) in shared {
        if keys.len() > 1 {
            out.coordination.push(Reason {
                kind: "shared_caller".into(),
                operations: keys.into_iter().collect(),
                selectors: vec![caller.into()],
                details: json!({}),
            });
        }
    }
    // A missing test recommendation is a coverage warning. Unresolved
    // semantics or callers, stale inputs and invalid graphs block assignment.
    if !report.valid
        || !out.blockers.is_empty()
        || impact.unknowns.iter().any(|u| u.kind != "no_linked_tests")
    {
        return out;
    }
    let mut completed = BTreeSet::new();
    while completed.len() < plan.operations.len() {
        let mut tasks = Vec::new();
        for op in &plan.operations {
            let key = op.key();
            let needs = &prerequisites[&key];
            if completed.contains(&key) || !needs.is_subset(&completed) {
                continue;
            }
            let targets = selectors
                .remove(&key)
                .unwrap_or_else(|| op.symbols.iter().map(|s| s.key.clone()).collect());
            tasks.push(Task {
                key,
                depends_on: needs.iter().cloned().collect(),
                selectors: targets.into_iter().collect(),
            });
        }
        if tasks.is_empty() {
            out.complete = false;
            out.blockers.push(Reason {
                kind: "coordination_cycle".into(),
                operations: prerequisites
                    .into_keys()
                    .filter(|k| !completed.contains(k))
                    .collect(),
                selectors: Vec::new(),
                details: json!({}),
            });
            out.groups.clear();
            break;
        }
        completed.extend(tasks.iter().map(|t| t.key.clone()));
        let stage = out.groups.len();
        out.groups.push(Group {
            stage,
            status: if stage == 0 { "ready" } else { "later" },
            tasks,
        });
    }
    out
}
