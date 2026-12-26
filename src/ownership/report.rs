//! The report of second owners: `aic check --report-shares`.

use std::fmt::Write;

use serde::Serialize;

use super::{KeptValue, ShareReason};
use crate::diagnostics::{attach_positions, DiagnosticSpan};
use crate::ir;
use crate::package_loader::ON_DISK;
use crate::span::Span;

/// One place where a value of a data type gets a second owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShareEntry {
    /// The expression whose value is kept.
    pub span: DiagnosticSpan,
    pub function: String,
    /// The value, as the text report names it.
    pub value: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub kept_by: KeptBy,
    /// Why the value cannot be handed over: `read_again`, `element`,
    /// `closure`, `caller` or `drop`.
    pub reason: &'static str,
    /// The next read of the value; only for `read_again`.
    pub later_use: Option<DiagnosticSpan>,
    /// Whether the share is made on every turn of a loop.
    pub in_loop: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeptBy {
    pub kind: &'static str,
    pub name: Option<String>,
}

/// The shares of `program`, by file and position, after
/// [`super::analyze_data`]. The modules of `std` are left out, unless one of
/// them is the module that is checked.
pub fn share_report(program: &ir::Program) -> Vec<ShareEntry> {
    let entry = program.module.as_ref().map(|path| path.join("."));
    let is_std = |module: &str| module == "std" || module.starts_with("std.");
    let entry_is_std = entry.as_deref().is_some_and(is_std);
    let is_reported = |kept: &&KeptValue| match kept.module.as_deref() {
        Some(module) if entry_is_std => entry.as_deref() == Some(module),
        Some(module) => !is_std(module),
        None => true,
    };
    entries(program.ownership.data.kept.iter().filter(is_reported))
}

/// Like [`share_report`], with the shares in all modules of `std`.
pub fn all_shares(program: &ir::Program) -> Vec<ShareEntry> {
    entries(program.ownership.data.kept.iter())
}

fn entries<'k>(kept: impl Iterator<Item = &'k KeptValue>) -> Vec<ShareEntry> {
    let mut entries: Vec<ShareEntry> = kept.filter_map(share_entry).collect();
    attach_positions(
        entries
            .iter_mut()
            .flat_map(|entry| std::iter::once(&mut entry.span).chain(entry.later_use.as_mut())),
        &ON_DISK,
    );
    entries
}

pub(super) fn share_entry(kept: &KeptValue) -> Option<ShareEntry> {
    let share = kept.share?;
    let span = |span: Span| DiagnosticSpan {
        file: kept.file.clone(),
        start: span.start,
        end: span.end,
        ..DiagnosticSpan::default()
    };
    let (kind, name) = kept.keeper.parts();
    Some(ShareEntry {
        span: span(kept.span),
        function: kept.function.clone(),
        value: kept.value.clone(),
        ty: kept.ty.clone(),
        kept_by: KeptBy {
            kind,
            name: name.map(str::to_string),
        },
        reason: share.reason.name(),
        later_use: share.later_use.map(span),
        in_loop: kept.in_loop,
    })
}

/// The report as text: two lines for each share, and the number of shares.
pub fn render_share_report(entries: &[ShareEntry]) -> String {
    let mut text = String::new();
    for entry in entries {
        let _ = writeln!(
            text,
            "{}: {} gets a second owner here: {}, and {}",
            position(&entry.span),
            entry.value,
            keeper_text(&entry.kept_by),
            reason_text(entry),
        );
        let in_loop = if entry.in_loop {
            ", on every turn of a loop"
        } else {
            ""
        };
        let _ = writeln!(text, "    type {}{in_loop}", entry.ty);
    }
    let _ = match entries.len() {
        0 => writeln!(text, "shares: none"),
        1 => writeln!(text, "shares: 1 place"),
        count => writeln!(text, "shares: {count} places"),
    };
    text
}

fn position(span: &DiagnosticSpan) -> String {
    format!("{}:{}", span.file, line_column(span))
}

fn line_column(span: &DiagnosticSpan) -> String {
    match (span.start_line, span.start_column) {
        (Some(line), Some(column)) => format!("{line}:{column}"),
        // The file cannot be read.
        _ => format!("byte {}", span.start),
    }
}

pub(super) fn keeper_text(keeper: &KeptBy) -> String {
    let name = keeper.name.as_deref().unwrap_or_default();
    match keeper.kind {
        "field" => format!("the field '{name}' keeps it"),
        "element" => format!("an element of '{name}' keeps it"),
        "variable" => format!("the variable '{name}' keeps it"),
        "list" => "the list keeps it".to_string(),
        "closure" => "the closure keeps it".to_string(),
        "result" => "the function returns it".to_string(),
        "dyn" => format!("the '{name}' value keeps it"),
        "branch" => "it becomes the value of the whole expression".to_string(),
        "for_loop" => "the `for` loop keeps it".to_string(),
        "operand" => "the operation needs it as it is now".to_string(),
        // A call, or the constructor of an enum variant.
        _ => format!("'{name}' keeps it"),
    }
}

pub(super) fn reason_text(entry: &ShareEntry) -> String {
    if let Some(later) = &entry.later_use {
        let at = line_column(later);
        return if later.start <= entry.span.start {
            format!("it is read again at {at}, on the next turn of the loop")
        } else {
            format!("it is read again at {at}")
        };
    }
    let owner = [
        (ShareReason::Element, "its container still holds it"),
        (
            ShareReason::Closure,
            "the closure around it needs it for its next call",
        ),
        (ShareReason::Caller, "it still belongs to the caller"),
        (
            ShareReason::Drop,
            "the value it is part of has a 'drop' method",
        ),
        (
            ShareReason::ScopeEnd,
            "what a closure or 'dyn' value holds is dropped when the scope ends",
        ),
    ];
    let found = owner
        .iter()
        .find(|(reason, _)| reason.name() == entry.reason);
    found
        .map_or("it is read again", |(_, text)| text)
        .to_string()
}
