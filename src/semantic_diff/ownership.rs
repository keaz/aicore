//! What `aic diff --semantic` says about ownership: parameters that a function takes now
//! and borrowed before, and values that get a second owner in the new version only. Both
//! come from the analysis behind `aic symbols` and `aic check --report-shares`, so a
//! change of comments, names or the layout gives no entry.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Value};

use super::{Declarations, FunctionSemantic};
use crate::ast;
use crate::diagnostics::DiagnosticSpan;
use crate::driver::has_errors;
use crate::machine_paths;
use crate::ownership::{Mode, ParameterMode, ShareEntry, ValueKind};

/// How sure it is that the caller loses the value of its argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Loss {
    Never,
    IfResultKept,
    Always,
}

impl Loss {
    fn of(param: &ParameterMode) -> Self {
        match (param.mode, param.value) {
            _ if param.uses_up => Loss::Always,
            // The caller can use the value, which then has a second owner.
            (Mode::Borrows, _) | (Mode::Takes, ValueKind::Data) => Loss::Never,
            _ if param.only_if_result_kept => Loss::IfResultKept,
            _ => Loss::Always,
        }
    }
}

/// A parameter that costs the caller more than before.
pub(super) struct ModeChange<'f> {
    before: &'f ParameterMode,
    after: &'f ParameterMode,
}

impl ModeChange<'_> {
    /// A caller that uses its argument afterwards does not compile any more. For data it
    /// does: there, only the cost is new.
    pub(super) fn is_breaking(&self) -> bool {
        Loss::of(self.after) > Loss::of(self.before)
    }

    /// The old and the new mode, in the form of `aic symbols --json`.
    pub(super) fn values(&self) -> [Option<Value>; 2] {
        [self.before, self.after].map(|param| Some(json!(param)))
    }
}

/// The parameters of both versions with the same name and type. For any other one,
/// `params_changed` says that the callers have to change.
pub(super) fn mode_changes<'f>(
    old: &'f FunctionSemantic,
    new: &'f FunctionSemantic,
) -> Vec<ModeChange<'f>> {
    let (Some(before), Some(after)) = (&old.modes, &new.modes) else {
        return Vec::new();
    };
    let declared = |function: &'f FunctionSemantic, name: &str| {
        let mut params = function.signature.params.iter();
        params.find(|param| param.split_once(": ").is_some_and(|(it, _)| it == name))
    };
    after
        .iter()
        .filter(|param| declared(old, &param.name) == declared(new, &param.name))
        .filter_map(|after| {
            let before = before.iter().find(|param| param.name == after.name)?;
            Some(ModeChange { before, after })
        })
        .filter(|change| {
            let modes = (change.before.mode, change.after.mode);
            change.is_breaking() || modes == (Mode::Borrows, Mode::Takes)
        })
        .collect()
}

/// The shares of the new version that the old one does not have.
pub(super) fn new_shares<'f>(
    old: &'f FunctionSemantic,
    new: &'f FunctionSemantic,
) -> Vec<&'f ShareEntry> {
    let (Some(before), Some(after)) = (&old.shares, &new.shares) else {
        return Vec::new();
    };
    let mut before: Vec<_> = before.iter().collect();
    let mut found: Vec<_> = after.iter().collect();
    for is_equal in [is_same_share, is_renamed_share] {
        found.retain(|share| {
            let known = before.iter().position(|old| is_equal(old, share));
            known.map(|index| before.remove(index)).is_none()
        });
    }
    found
}

fn is_same_share(old: &ShareEntry, new: &ShareEntry) -> bool {
    let facts = |share: &ShareEntry| (share.value.clone(), share.in_loop);
    facts(old) == facts(new) && is_renamed_share(old, new)
}

/// The value or the variable that keeps it can have another name now, and the share can
/// have left a loop.
fn is_renamed_share(old: &ShareEntry, new: &ShareEntry) -> bool {
    let is_local = matches!(new.kept_by.kind, "variable" | "element");
    old.ty == new.ty
        && old.reason == new.reason
        && old.kept_by.kind == new.kept_by.kind
        && (is_local || old.kept_by.name == new.kept_by.name)
        && (old.in_loop || !new.in_loop)
}

/// The share in the form of `aic check --report-shares --json`, with the position in the
/// new file and without its path.
pub(super) fn share_value(share: &ShareEntry) -> Value {
    let position =
        |span: &DiagnosticSpan| json!({ "line": span.start_line, "column": span.start_column });
    json!({
        "value": share.value,
        "type": share.ty,
        "kept_by": share.kept_by,
        "reason": share.reason,
        "in_loop": share.in_loop,
        "at": position(&share.span),
        "later_use": share.later_use.as_ref().map(position),
    })
}

impl Declarations {
    /// Compiles the program at `path`. One with errors has no modes and no shares.
    pub(super) fn add_ownership(&mut self, path: &Path) {
        let Some(mut front) = self.modes.add_program(path) else {
            return;
        };
        if has_errors(&front.diagnostics) {
            return;
        }
        let mut shares: BTreeMap<String, Vec<ShareEntry>> = BTreeMap::new();
        for share in front.share_report() {
            let file = machine_paths::canonical_machine_path(Path::new(&share.span.file));
            let of_file = shares.entry(file).or_default();
            // The default body of a trait has the same share for each `impl` that uses it.
            let is_known = |it: &ShareEntry| it.span == share.span && it.kept_by == share.kept_by;
            if !of_file.iter().any(is_known) {
                of_file.push(share);
            }
        }
        self.shares = Some(shares);
    }

    /// The shares in `function`, with those of its closures.
    pub(super) fn shares_of(&self, function: &ast::Function) -> Option<Vec<ShareEntry>> {
        let shares = self.shares.as_ref()?.get(&self.file);
        let is_inside = |share: &&ShareEntry| {
            function.span.start <= share.span.start && share.span.end <= function.span.end
        };
        Some(
            shares
                .into_iter()
                .flatten()
                .filter(is_inside)
                .cloned()
                .collect(),
        )
    }
}
