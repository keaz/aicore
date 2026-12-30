//! Changes that nobody reads (`E6011`).
//!
//! `arc_get`, `read_lock` and `tl_get` give each `Map` and `Set` in their result a handle of
//! its own. A change of it reaches neither the stored value nor another reader, so a program
//! that changes it and never looks at it again does work for nothing. Most likely the change
//! was meant for the stored value.
//!
//! The walk gives such a result the origin [`Source::Read`]. A change by a function of
//! `std.map` or `std.set` waits in [`State::unread`] until something looks at the map. Each
//! use of the value counts as such a look, but for a few that surely do not:
//!
//! - a new name, also with a pattern, or an assignment to a variable,
//! - the argument that a function of `std.map` or `std.set` changes and returns,
//! - a statement that does nothing with the value.
//!
//! The functions of `std.map` and `std.set` only look at the map. Everything else can keep
//! it: a call, a closure, a struct. Later changes can then have a reader that the walk does
//! not see ([`State::kept`]). So the warning says nothing in a case of doubt. It leaves out a
//! change in a function of the program that gets the map, too.

use super::walk::{overlaps, Origin, Value};
use super::*;

/// The functions of `std.concurrent` whose result has maps of its own.
const READERS: [&str; 3] = ["arc_get", "read_lock", "tl_get"];

/// A change of the part `path` of the value that the call `read` returned.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Unread {
    pub(super) read: ir::NodeId,
    pub(super) span: Span,
    path: Vec<String>,
    by: Changer,
}

/// The calls that read a stored value, and the functions that only look at a map or change
/// it.
#[derive(Debug, Default)]
pub(super) struct StoredReads {
    readers: BTreeSet<ir::SymbolId>,
    of_maps: BTreeSet<ir::SymbolId>,
}

impl StoredReads {
    pub(super) fn new(analysis: &Analysis) -> Self {
        let mut found = StoredReads::default();
        for (symbol, info) in &analysis.functions {
            match info.module.as_deref() {
                Some("std.concurrent") if READERS.contains(&info.func.name.as_str()) => {
                    found.readers.insert(*symbol);
                }
                Some("std.map" | "std.set") if !info.func.is_intrinsic => {
                    found.of_maps.insert(*symbol);
                }
                _ => {}
            }
        }
        found
    }

    pub(super) fn are_in(&self, func: &ir::Function) -> bool {
        if self.readers.is_empty() {
            return false;
        }
        let mut found = false;
        visit_block(&func.body, &mut |expr| {
            found |= matches!(&expr.kind, ir::ExprKind::Call { symbol: Some(symbol), .. }
                if self.readers.contains(symbol));
        });
        found
    }

    pub(super) fn is_reader(&self, targets: &[ir::SymbolId]) -> bool {
        matches!(targets, [target] if self.readers.contains(target))
    }

    pub(super) fn is_of_map(&self, target: ir::SymbolId) -> bool {
        self.of_maps.contains(&target)
    }
}

impl ChangeWalker<'_, '_> {
    /// Something looks at the value now, and does not keep it.
    pub(super) fn look_at(&mut self, value: &Value) {
        if self.state.unread.is_empty() {
            return;
        }
        for Origin { source, path, .. } in value {
            let Source::Read(read) = source else {
                continue;
            };
            let is_seen = |it: &Unread| it.read == *read && overlaps(&it.path, path);
            let (seen, left) = std::mem::take(&mut self.state.unread)
                .into_iter()
                .partition(is_seen);
            self.state.unread = left;
            let seen: BTreeSet<Unread> = seen;
            self.found.read.extend(seen);
        }
    }

    /// Something gets the value and can look at it at any time from now on.
    pub(super) fn give_away(&mut self, value: &Value) {
        self.look_at(value);
        for origin in value {
            if let Source::Read(read) = origin.source {
                self.state.kept.insert(read);
            }
        }
    }

    /// The call `read` returns a new value. The one that it returned in an earlier round of a
    /// loop is gone, unless a variable still has it.
    pub(super) fn read_again(&mut self, read: ir::NodeId) {
        let mut origins = self.state.values.values().flatten();
        if !origins.any(|origin| origin.source == Source::Read(read)) {
            self.state.unread.retain(|it| it.read != read);
            self.state.kept.remove(&read);
        }
    }

    /// `by` changes the part `path` of the value that the call `read` returned.
    pub(super) fn change_read(
        &mut self,
        read: ir::NodeId,
        path: &[String],
        span: Span,
        by: &Changer,
    ) {
        let change = Unread {
            read,
            span,
            path: path.to_vec(),
            by: by.clone(),
        };
        let is_direct = by
            .param
            .is_some_and(|(function, _)| self.search.stored_reads.is_of_map(function));
        if !is_direct || self.state.kept.contains(&read) {
            self.found.read.insert(change);
        } else {
            self.state.unread.insert(change.clone());
            self.found.changes_of_reads.insert(change);
        }
    }
}

impl Search<'_, '_> {
    /// A warning for the first lost change of each value that the function got.
    pub(super) fn lost_changes(&self, info: &FnInfo, walked: &Walked) -> Vec<Diagnostic> {
        let mut first: BTreeMap<ir::NodeId, &Unread> = BTreeMap::new();
        for change in walked.changes_of_reads.difference(&walked.read) {
            let known = first.entry(change.read).or_insert(change);
            if change.span.start < known.span.start {
                *known = change;
            }
        }
        if first.is_empty() {
            return Vec::new();
        }
        let mut calls = BTreeMap::new();
        visit_block(&info.func.body, &mut |expr| {
            if let (true, ir::ExprKind::Call { symbol, .. }) =
                (first.contains_key(&expr.node), &expr.kind)
            {
                calls.insert(expr.node, (expr.span, *symbol));
            }
        });
        let lost = first.into_iter().filter_map(|(read, change)| {
            let (span, reader) = *calls.get(&read)?;
            Some(self.lost_change(info, change, span, &self.analysis.functions[&reader?]))
        });
        lost.collect()
    }

    fn lost_change(
        &self,
        info: &FnInfo,
        change: &Unread,
        read: Span,
        reader: &FnInfo,
    ) -> Diagnostic {
        let reader = &reader.func.name;
        let what = change
            .by
            .param
            .map_or_else(|| "the map".to_string(), |changed| self.what(changed));
        let message =
            format!("this change is lost: nothing reads {what} from '{reader}' afterwards");
        let help = match reader.as_str() {
            "arc_get" => {
                "`arc_get` gives a value of its own, so the one in the `Arc` stays as it is; when each owner should see the change, put a `Mutex` around the value, as in `Arc[Mutex[Map[K, V]]]`"
            }
            "read_lock" => {
                "`read_lock` gives a value of its own, so the one in the lock stays as it is; to change that one, use the guard of `write_lock`"
            }
            _ => {
                "`tl_get` gives a value of its own, so the one of the thread stays as it is; to change that one, give the changed value to `tl_set`"
            }
        };
        let mut warning = Diagnostic::warning("E6011", message, &info.file, change.span);
        if let Some(label) = self.label_of(&change.by) {
            warning.spans[0].label = Some(shown_string(label));
        }
        let from = format!("'{reader}' gives the value here");
        Walker::note(Some(&mut warning), &info.file, read, from);
        warning.with_help(help)
    }
}
