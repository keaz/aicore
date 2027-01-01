//! Receipts describe the ordered, checked overlay. Neither a plan path nor
//! independently approved document previews authorize a write.
use super::*;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Operation {
    pub key: plan::OperationKey,
    pub fingerprint: String,
    pub depends_on: Vec<plan::OperationKey>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    pub session_id: String,
    pub selector: String,
    pub handle: String,
    pub generation: u64,
    pub expires_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    pub protocol_version: String,
    pub compiler: String,
    pub project_root: String,
    pub offline: bool,
    pub impact: bool,
    pub context_revision: String,
    pub operations: Vec<Operation>,
    pub leases: Vec<Grant>,
    pub inputs: BTreeMap<String, Option<String>>,
    pub outputs: BTreeMap<String, String>,
    pub edits: String,
}

pub(super) fn operations(plan: &PlanAnalysis) -> Vec<Operation> {
    plan.operations
        .iter()
        .map(|op| Operation {
            key: op.key(),
            fingerprint: op.fingerprint.clone(),
            depends_on: op.dependencies.clone(),
        })
        .collect()
}

fn grants(state: &SessionState, plan: &PlanAnalysis) -> Vec<Grant> {
    let keys: BTreeSet<_> = plan
        .operations
        .iter()
        .flat_map(|op| op.symbols.iter())
        .filter(|s| !s.synthetic)
        .map(|s| &s.key)
        .collect();
    state
        .locks
        .iter()
        .filter(|l| keys.contains(&l.target.key))
        .map(|l| Grant {
            session_id: l.session_id.clone(),
            selector: l.target.key.clone(),
            handle: l.handle.clone(),
            generation: l.generation,
            expires_ms: l.expires_ms,
        })
        .collect()
}

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn compiler() -> anyhow::Result<String> {
    // Package versions can stay the same across many development builds.
    static ID: OnceLock<String> = OnceLock::new();
    if let Some(id) = ID.get() {
        return Ok(id.clone());
    }
    let mut hash = Sha256::new();
    std::io::copy(&mut fs::File::open(std::env::current_exe()?)?, &mut hash)?;
    let id = format!("{}+{:x}", env!("CARGO_PKG_VERSION"), hash.finalize());
    Ok(ID.get_or_init(|| id).clone())
}

pub(super) fn file_digest(path: &Path) -> anyhow::Result<Option<String>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(digest(&bytes))),
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound && fs::symlink_metadata(path).is_err() =>
        {
            Ok(None)
        }
        Err(e) => Err(Problem::new(
            "unreadable_input",
            format!("cannot verify {}: {e}", path.display()),
            "inspect_project",
            json!({"file":display_path(path)}),
        )
        .into()),
    }
}

fn inputs(
    root: &Path,
    paths: &BTreeSet<PathBuf>,
) -> anyhow::Result<BTreeMap<String, Option<String>>> {
    paths
        .iter()
        .map(|path| Ok((relativize_path(root, path), file_digest(path)?)))
        .collect()
}

pub(super) fn validate_path(root: &Path, path: &Path) -> Result<(), Problem> {
    // New files need the same boundary check as existing files, including
    // when an ancestor is a link or belongs to another package.
    let invalid = || {
        Problem::new(
            "outside_project",
            "session edits must name a source file in this package",
            "fix_document",
            json!({"path":path}),
        )
    };
    let relative = path.strip_prefix(root).map_err(|_| invalid())?;
    if !crate::package_workflow::is_source(path) {
        return Err(invalid());
    }
    let mut prefix = root.to_owned();
    for part in relative.components() {
        let std::path::Component::Normal(name) = part else {
            return Err(invalid());
        };
        let name = name.to_str().ok_or_else(invalid)?;
        prefix.push(name);
        if name.starts_with('.')
            || !crate::package_workflow::is_name_in_package(name)
            || fs::symlink_metadata(&prefix).is_ok_and(|m| m.file_type().is_symlink())
            || crate::project_root::has_manifest(&prefix)
        {
            return Err(invalid());
        }
    }
    Ok(())
}

/// A context query rooted at the package includes the original entry and
/// its imports. The plan also covers files seen only in intermediate checks.
fn base_files(root: &Path, offline: bool) -> anyhow::Result<BTreeSet<PathBuf>> {
    let mut files = leases::project_inputs(root)?;
    if let Ok(front) = crate::driver::run_frontend_with_options(root, FrontendOptions { offline }) {
        files.insert(PathBuf::from(front.file));
        files.extend(front.module_files.values().map(PathBuf::from));
    }
    Ok(files)
}

pub(super) fn stale_context(plan: &PlanAnalysis, current: &str) -> Option<Problem> {
    plan.context_revision
        .as_ref()
        .filter(|expected| expected.as_str() != current)
        .map(|expected| {
            Problem::new(
                "stale_context",
                "the originating context no longer describes this project",
                "refresh_context",
                json!({"expected":expected,"current":current}),
            )
        })
}

pub(super) fn check_context(root: &Path, plan: &PlanAnalysis) -> anyhow::Result<()> {
    if plan.context_revision.is_some() {
        if let Some(cause) = stale_context(
            plan,
            &crate::context_query::revision_of(base_files(root, false)?),
        ) {
            return Err(cause.into());
        }
    }
    Ok(())
}

pub(super) fn moved(path: Option<&Path>) -> Problem {
    Problem::new(
        "stale_revision",
        "inputs changed during validation",
        "preview_again",
        json!({"file":path}),
    )
}

pub(super) struct Review {
    pub selectors: Vec<String>,
    pub reply: SessionReply,
    pub receipt: Option<Receipt>,
    pub project: PatchedProject,
}

#[derive(Default)]
pub(super) struct Options {
    pub limit: Option<usize>,
    pub groups: bool,
    pub if_revision: Option<String>,
}

pub(super) fn command(
    project: &Path,
    path: &Path,
    offline: bool,
    now: Option<u64>,
    options: Options,
) -> anyhow::Result<SessionReply> {
    let root = session_root(project)?;
    let _reader = crate::project_root::session_reader(&root)?;
    let state = load_state(&root)?;
    let plan = plan::normalize(&root, path)?;
    let mut reviewed = review(&root, path, plan, &state, offline, now, options)?;
    if let Some(receipt) = &reviewed.receipt {
        reviewed.reply.json["receipt"] = json!(receipt);
    }
    reviewed.reply.text.push_str(&format!(
        "\n{} file(s) would change",
        reviewed.project.changes().count()
    ));
    Ok(reviewed.reply)
}

pub(super) fn review(
    root: &Path,
    path: &Path,
    plan: PlanAnalysis,
    state: &SessionState,
    offline: bool,
    now_ms: Option<u64>,
    options: Options,
) -> anyhow::Result<Review> {
    let Options {
        limit,
        groups,
        if_revision,
    } = options;
    if limit == Some(0) {
        return Err(Problem::new(
            "invalid_limit",
            "impact limit must be positive",
            "fix_request",
            json!({}),
        )
        .into());
    }
    let mut files = base_files(root, offline)?;
    let before = inputs(root, &files)?;
    let context_revision = crate::context_query::revision_of(files.clone());
    let index = SessionIndex::read(root, false)?;
    let mut plan = check_ordered(root, plan, state, true, now_ms, &index.symbols);
    let issue = if !index.status.complete {
        Some(Problem::new(
            "symbol_index_partial",
            "repair all skipped source files before publication",
            "repair_index",
            json!({"index":index.status}),
        ))
    } else {
        stale_context(&plan, &context_revision)
    };
    if let Some(cause) = issue {
        plan.conflicts.push(SessionConflictEntry {
            kind: cause.kind.into(),
            message: cause.message.clone(),
            cause: Some(cause),
            symbol: None,
            sessions: Vec::new(),
            operation_ids: Vec::new(),
            patches: Vec::new(),
        });
    }
    let mut overlay =
        validate_overlay(root, path, offline, &plan, limit.is_some()).map_err(|e| {
            Problem::new(
                "validation_failed",
                format!("{e:#}"),
                "fix_project",
                json!({}),
            )
        })?;
    let impact = limit
        .map(|n| impact::analyze(root, offline, &mut overlay, &index, n))
        .transpose()?;
    let mut outputs = BTreeMap::new();
    let mut originals = BTreeMap::new();
    for (file, old, new) in overlay.project.changes() {
        validate_path(root, file)?;
        files.insert(file.to_path_buf());
        let key = relativize_path(root, file);
        originals.insert(key.clone(), old.map(|s| digest(s.as_bytes())));
        outputs.insert(key, digest(new.as_bytes()));
    }
    files.extend(overlay.checked);
    let read = inputs(root, &files)?;
    for (file, hash) in before.iter().chain(&originals) {
        if read.get(file) != Some(hash) {
            return Err(moved(Some(Path::new(file))).into());
        }
    }
    if crate::context_query::revision_of(base_files(root, offline)?) != context_revision {
        return Err(moved(None).into());
    }
    let receipt = Receipt {
        protocol_version: client::EXTENDED.into(),
        compiler: compiler()?,
        project_root: display_path(root),
        offline,
        impact: limit.is_some(),
        context_revision,
        operations: operations(&plan),
        leases: grants(state, &plan),
        inputs: read,
        outputs,
        edits: plan::fingerprint(&overlay.edits)?,
    };
    let revision = plan::fingerprint(&receipt)?;
    let mut result = overlay.report;
    result.command = "plan".into();
    let stale = if_revision
        .filter(|expected| *expected != revision)
        .map(|expected| {
            Problem::new(
                "stale_revision",
                "sources, operations or grants have changed since review",
                "preview_again",
                json!({"expected":expected,"current":revision}),
            )
        });
    if stale.is_some() {
        result.ok = false;
        result.valid = false;
    }
    // Compilation may have crossed an expiry boundary while the read lock was held.
    let now = now_ms.unwrap_or_else(current_time_ms);
    if result.valid && receipt.leases.iter().any(|g| g.expires_ms <= now) {
        return Err(Problem::new(
            "lock_expired",
            "a lease expired while validating the plan",
            "reacquire",
            json!({}),
        )
        .into());
    }
    let mut reply = SessionReply::new(
        &result,
        format!(
            "session plan {} ({})",
            revision,
            if result.valid { "valid" } else { "rejected" }
        ),
        result.valid,
    )?
    .with_index(&index.status, true)
    .with_operations(&result.operations, true)
    .with_conflicts(&result.conflicts, true);
    if let Some(mut impact) = impact {
        impact.revision = revision.clone();
        reply.text.push_str(&format!(
            "\nImpact: {} changes, {} unknowns",
            impact.findings.len(),
            impact.unknowns.len()
        ));
        for finding in &impact.findings {
            reply.text.push_str(&format!(
                "\n{} ({}) {} caller(s), {} recommended test(s)",
                finding.change.selector,
                finding.change.file,
                finding.callers.len(),
                finding.tests.len()
            ));
        }
        if groups {
            let suggestions = groups::suggest(&plan, &result, &impact, stale.as_ref());
            suggestions.describe(&mut reply.text);
            reply.json["suggestions"] = json!(suggestions);
        }
        reply.json["impact"] = json!(impact);
    }
    reply.json["revision"] = json!(revision);
    reply.json["context_revision"] = json!(receipt.context_revision);
    reply.json["edits"] = json!(overlay.edits);
    for change in &overlay.edits {
        let edit = &change.edit;
        reply.text.push_str(&format!(
            "\n{} {} {}..{}\n- {}\n+ {}",
            change.key.operation_id, edit.file, edit.start, edit.end, edit.before, edit.after
        ));
    }
    if let Some(err) = stale {
        reply.text.push_str(&format!("\n{}", err.message));
        reply.json["error"] = json!(err);
    } else if !result.valid && result.conflicts.is_empty() {
        reply.json["error"] = json!(Problem::new(
            "validation_failed",
            "the combined program has errors",
            "fix_project",
            json!({"diagnostics":result.diagnostics.len()})
        ));
    }
    Ok(Review {
        selectors: plan
            .operations
            .iter()
            .flat_map(|op| op.symbols.iter().map(activity::selector))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        reply,
        receipt: result.valid.then_some(receipt),
        project: overlay.project,
    })
}
