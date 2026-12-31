//! What `liyana diff --semantic` says about ownership: parameters that a function takes now
//! and borrowed before, and values that get a second owner in the new version only. Both
//! come from the analysis behind `liyana symbols` and `liyana check --report-shares`, so a
//! change of comments, names or the layout gives no entry.

use std::path::Path;

use serde_json::{json, Value};

use super::{Declarations, FunctionSemantic};
use crate::ast;
use crate::diagnostics::DiagnosticSpan;
use crate::driver::{has_errors, FrontendOutput};
use crate::machine_paths;
use crate::ownership::{pair_shares, ParameterMode, ShareEntry, ShareFacts};

/// A parameter that costs the caller more than before.
pub(super) struct ModeChange<'f> {
    before: &'f ParameterMode,
    after: &'f ParameterMode,
}

impl ModeChange<'_> {
    pub(super) fn is_breaking(&self) -> bool {
        self.after.loses_more_than(self.before)
    }

    /// The old and the new mode, in the form of `liyana symbols --json`.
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
        .filter(|change| change.after.costs_more_than(change.before))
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
    let facts = |shares: &'f [ShareEntry]| shares.iter().map(ShareFacts::of).collect::<Vec<_>>();
    let new = pair_shares(&facts(before), &facts(after)).new;
    new.into_iter().map(|index| &after[index]).collect()
}

/// The share in the form of `liyana check --report-shares --json`, with the position in the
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
        if let Some(mut front) = self.modes.load(path) {
            self.add_ownership_of(&mut front);
        }
    }

    /// The same for a compiled program. The modes come second: they need no new analysis
    /// when the program has the one for the shares.
    pub(super) fn add_ownership_of(&mut self, front: &mut FrontendOutput) {
        self.add_shares(front);
        self.modes.add(front);
    }

    /// Adds the values of a compiled program that get a second owner.
    fn add_shares(&mut self, front: &mut FrontendOutput) {
        if has_errors(&front.diagnostics) {
            return;
        }
        let shares = self.shares.get_or_insert_default();
        for share in front.share_report() {
            let file = machine_paths::canonical_machine_path(Path::new(&share.span.file));
            let of_file = shares.entry(file).or_default();
            // The default body of a trait has the same share for each `impl` that uses it.
            let is_known = |it: &ShareEntry| it.span == share.span && it.kept_by == share.kept_by;
            if !of_file.iter().any(is_known) {
                of_file.push(share);
            }
        }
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
