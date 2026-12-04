//! `aic explain <code>`: per-code explanations built from the diagnostic
//! catalog (`docs/errors/catalog.md`, see [`crate::diagnostic_catalog`]).
//!
//! Each explanation gives the cause (the catalog description), a wrong and a
//! right example (the catalog's trigger and fix programs) and a fix strategy:
//! the edit that turns the wrong example into the right one, whether
//! `aic diag apply-fixes` applies the compiler's own fix, and how to confirm
//! the fix. Codes produced outside a single source file (packages, the CLI,
//! the self-host compiler) explain how they are produced and resolved.

use serde::{Deserialize, Serialize};

use crate::diag_fixes::applies_fixes_for;
use crate::diagnostic_catalog::{catalog_row, selfhost_meaning, CatalogRow};
use crate::diagnostic_codes::{is_registered, is_valid_format, REGISTERED_DIAGNOSTIC_CODES};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiagnosticExplanation {
    pub code: String,
    pub known: bool,
    /// Subsystem and how the code is produced.
    pub title: String,
    /// The cause: what the compiler reports with this code.
    pub summary: String,
    /// Catalog mode: `check`, `warn-unused`, `build`, `cli`, `package`,
    /// `selfhost`, `internal`, `reserved` or `retired`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// A minimal program that reports the code (runnable modes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrong_example: Option<String>,
    /// The same program, fixed (runnable modes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_example: Option<String>,
    /// How the code is produced (modes other than the runnable ones).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub produced_by: Option<String>,
    /// What the code means in the self-host compiler, when that compiler
    /// reuses it with another meaning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selfhost_meaning: Option<String>,
    /// The fix strategy, specific to the code.
    pub remediation: Vec<String>,
    pub spec_refs: Vec<String>,
    /// The wrong and the right example (runnable modes), or a command.
    pub examples: Vec<String>,
}

pub fn explain(code: &str) -> DiagnosticExplanation {
    let normalized = code.trim().to_ascii_uppercase();
    if !is_valid_format(&normalized) {
        return unknown_entry(
            normalized,
            "invalid diagnostic code format",
            "diagnostic codes must use E#### format",
            vec!["use `aic explain E1234` format".to_string()],
            vec!["aic explain E2001".to_string()],
        );
    }
    if !is_registered(&normalized) {
        return unknown_entry(
            normalized,
            "unknown diagnostic code",
            "this code is not in the current diagnostic registry",
            vec![
                "check the compiler version and diagnostic registry".to_string(),
                "run `aic diag --json <file>` to inspect emitted codes".to_string(),
            ],
            vec!["aic diag --json examples/e7/explain_trigger.aic".to_string()],
        );
    }
    let Some(row) = catalog_row(&normalized) else {
        // Every registered code has a catalog row (checked by
        // `tests/diagnostic_catalog_tests.rs`); this guards a build whose
        // catalog lags the registry.
        return unknown_entry(
            normalized,
            "registered code without a catalog entry",
            "the code is registered but docs/errors/catalog.md has no row for it",
            vec!["read the message and help lines of the diagnostic itself".to_string()],
            Vec::new(),
        );
    };
    explain_row(row)
}

fn unknown_entry(
    code: String,
    title: &str,
    summary: &str,
    remediation: Vec<String>,
    examples: Vec<String>,
) -> DiagnosticExplanation {
    DiagnosticExplanation {
        code,
        known: false,
        title: title.to_string(),
        summary: summary.to_string(),
        mode: None,
        wrong_example: None,
        right_example: None,
        produced_by: None,
        selfhost_meaning: None,
        remediation,
        spec_refs: vec!["docs/diagnostic-codes.md".to_string()],
        examples,
    }
}

fn explain_row(row: &CatalogRow) -> DiagnosticExplanation {
    let number = row.code[1..].parse::<u32>().unwrap_or_default();
    let (subsystem, subsystem_refs) = subsystem(number);
    let title = format!("{subsystem} ({})", mode_label(&row.mode));
    let mut spec_refs = vec!["docs/errors/catalog.md".to_string()];
    spec_refs.extend(subsystem_refs.iter().map(|path| path.to_string()));
    let selfhost_meaning = selfhost_meaning(&row.code).map(str::to_string);

    let (wrong_example, right_example, produced_by, remediation, examples) =
        match (row.trigger_program(), row.fix_program()) {
            (Some(wrong), Some(right)) if row.is_runnable() => (
                Some(wrong.to_string()),
                Some(right.to_string()),
                None,
                runnable_strategy(&row.code, &row.mode, wrong, right),
                vec![wrong.to_string(), right.to_string()],
            ),
            _ => (
                None,
                None,
                Some(row.trigger.clone()),
                described_strategy(row),
                Vec::new(),
            ),
        };

    DiagnosticExplanation {
        code: row.code.clone(),
        known: true,
        title,
        summary: row.description.clone(),
        mode: Some(row.mode.clone()),
        wrong_example,
        right_example,
        produced_by,
        selfhost_meaning,
        remediation,
        spec_refs,
        examples,
    }
}

/// Subsystem name and reference docs for a code number (see "Subsystem
/// ranges" in `docs/diagnostic-codes.md`).
fn subsystem(number: u32) -> (&'static str, &'static [&'static str]) {
    match number {
        0..=999 => ("lexer diagnostic", &["docs/syntax.md"]),
        1000..=1099 => ("parser diagnostic", &["docs/syntax.md", "docs/spec.md"]),
        1100..=1199 => ("name resolution diagnostic", &["docs/spec.md"]),
        1200..=1399 => ("type checker diagnostic", &["docs/type-system.md"]),
        2000..=2099 => (
            "effect checker diagnostic",
            &["docs/reference/effects.md", "docs/effect-system.md"],
        ),
        2100..=2199 => (
            "module and package diagnostic",
            &["docs/package-workflow.md"],
        ),
        4000..=4099 => ("contract diagnostic", &["docs/contracts.md"]),
        5000..=5099 => ("code generation diagnostic", &["docs/llvm-backend.md"]),
        5100..=5299 => (
            "self-host backend and driver diagnostic",
            &["docs/selfhost/scope-decision.md"],
        ),
        6000..=6999 => (
            "std compatibility diagnostic",
            &["docs/std-compatibility.md"],
        ),
        _ => ("diagnostic", &[]),
    }
}

fn mode_label(mode: &str) -> &'static str {
    match mode {
        "check" => "reported by `aic check`",
        "warn-unused" => "warning from `aic check --warn-unused`",
        "build" => "reported by `aic build` code generation",
        "cli" => "reported by a CLI command",
        "package" => "reported while loading modules and packages",
        "selfhost" => "reported by the self-host compiler only",
        "internal" => "internal check that accepted programs do not reach",
        "reserved" => "reserved, never emitted",
        "retired" => "retired, no longer emitted",
        _ => "see the catalog",
    }
}

/// Fix strategy for a code whose catalog row has trigger and fix programs.
fn runnable_strategy(code: &str, mode: &str, wrong: &str, right: &str) -> Vec<String> {
    let mut strategy = Vec::new();
    let hunks = diff_hunks(wrong, right);
    if (1..=MAX_STRATEGY_EDITS).contains(&hunks.len()) {
        strategy.push(format!(
            "Change the wrong example into the right one: {}.",
            hunks.join("; ")
        ));
    } else {
        strategy.push("Rewrite the code the way the right example does.".to_string());
    }
    if applies_fixes_for(code) {
        strategy.push(
            "Run `aic diag apply-fixes <file>`: it applies the fix the compiler attaches to this diagnostic."
                .to_string(),
        );
    }
    strategy.push(
        match mode {
            "warn-unused" => "Re-run `aic check --warn-unused` to confirm the warning is gone.",
            "build" => {
                "Re-run `aic build`: code generation reports this code after `aic check` passes."
            }
            _ => "Re-run `aic check` to confirm the code is gone.",
        }
        .to_string(),
    );
    strategy
}

/// Fix strategy for a code produced outside a single source file: the
/// catalog's fix cell, plus what to do when an internal check fires.
fn described_strategy(row: &CatalogRow) -> Vec<String> {
    let mut strategy = vec![row.fix.clone()];
    match row.mode.as_str() {
        "internal" => strategy.push(
            "If this code appears, report it as a compiler bug with the program that produced it."
                .to_string(),
        ),
        "selfhost" => strategy.push(
            "The self-host compiler is frozen (docs/selfhost/scope-decision.md); the Rust compiler is the reference."
                .to_string(),
        ),
        _ => {}
    }
    strategy
}

/// Most edits listed in a fix strategy; a bigger rewrite points at the
/// right example instead.
const MAX_STRATEGY_EDITS: usize = 3;

/// Token-level edits that turn `wrong` into `right`, rendered as
/// "replace `a` with `b`", "insert `b`" or "remove `a`".
pub fn diff_hunks(wrong: &str, right: &str) -> Vec<String> {
    let a = tokens(wrong);
    let b = tokens(right);
    // Longest common subsequence table, filled from the end.
    let mut lcs = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut hunks = Vec::new();
    let (mut i, mut j) = (0, 0);
    let (mut removed, mut inserted) = (String::new(), String::new());
    let mut flush = |removed: &mut String, inserted: &mut String| {
        let (old, new) = (removed.trim(), inserted.trim());
        match (old.is_empty(), new.is_empty()) {
            (false, false) => hunks.push(format!("replace `{old}` with `{new}`")),
            (true, false) => hunks.push(format!("insert `{new}`")),
            (false, true) => hunks.push(format!("remove `{old}`")),
            (true, true) => {}
        }
        removed.clear();
        inserted.clear();
    };
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            let pending = !removed.is_empty() || !inserted.is_empty();
            if pending && a[i].trim().is_empty() {
                // Whitespace between two changes belongs to one edit:
                // `insert `, B => 2`` rather than two inserts.
                removed.push_str(a[i]);
                inserted.push_str(b[j]);
            } else {
                flush(&mut removed, &mut inserted);
            }
            i += 1;
            j += 1;
        } else if j < b.len() && (i == a.len() || lcs[i][j + 1] >= lcs[i + 1][j]) {
            inserted.push_str(b[j]);
            j += 1;
        } else {
            removed.push_str(a[i]);
            i += 1;
        }
    }
    flush(&mut removed, &mut inserted);
    hunks
}

/// Splits a program into whitespace runs, identifiers, numbers, string and
/// char literals, multi-character operators and single characters.
fn tokens(text: &str) -> Vec<&str> {
    const OPERATORS: &[&str] = &[
        "..=", "->", "=>", "::", "==", "!=", "<=", ">=", "&&", "||", "..",
    ];
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let rest = &text[start..];
        let first = rest.chars().next().expect("non-empty rest");
        let len = if first.is_whitespace() {
            rest.find(|ch: char| !ch.is_whitespace())
                .unwrap_or(rest.len())
        } else if first.is_alphanumeric() || first == '_' {
            rest.find(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
                .unwrap_or(rest.len())
        } else if first == '"' {
            quoted_len(bytes, start, b'"').unwrap_or(1)
        } else if first == '\'' {
            quoted_len(bytes, start, b'\'')
                .filter(|len| *len <= 12)
                .unwrap_or(1)
        } else if let Some(op) = OPERATORS.iter().find(|op| rest.starts_with(**op)) {
            op.len()
        } else {
            first.len_utf8()
        };
        out.push(&text[start..start + len]);
        start += len;
    }
    out
}

/// Length of a quoted literal starting at `start`, honoring `\` escapes.
fn quoted_len(bytes: &[u8], start: usize, quote: u8) -> Option<usize> {
    let mut index = start + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            byte if byte == quote => return Some(index + 1 - start),
            _ => index += 1,
        }
    }
    None
}

pub fn explain_text(entry: &DiagnosticExplanation) -> String {
    let mut out = String::new();
    out.push_str(&format!("{}: {}\n", entry.code, entry.title));
    out.push_str(&format!("cause: {}\n", entry.summary));
    if let Some(wrong) = &entry.wrong_example {
        out.push_str(&format!("wrong example:\n  {wrong}\n"));
    }
    if let Some(right) = &entry.right_example {
        out.push_str(&format!("right example:\n  {right}\n"));
    }
    if let Some(produced_by) = &entry.produced_by {
        out.push_str(&format!("produced by: {produced_by}\n"));
    }
    if let Some(meaning) = &entry.selfhost_meaning {
        out.push_str(&format!("self-host meaning: {meaning}\n"));
    }
    let lists = [
        ("fix strategy", &entry.remediation),
        ("spec refs", &entry.spec_refs),
    ];
    for (label, items) in lists {
        if items.is_empty() {
            continue;
        }
        out.push_str(label);
        out.push_str(":\n");
        for item in items {
            out.push_str("- ");
            out.push_str(item);
            out.push('\n');
        }
    }
    if entry.wrong_example.is_none() && !entry.examples.is_empty() {
        out.push_str("examples:\n");
        for item in &entry.examples {
            out.push_str("- ");
            out.push_str(item);
            out.push('\n');
        }
    }
    out
}

/// Every registered code has a catalog-backed explanation.
pub fn registry_explain_coverage() -> bool {
    REGISTERED_DIAGNOSTIC_CODES
        .iter()
        .all(|code| explain(code).known)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::diagnostic_codes::REGISTERED_DIAGNOSTIC_CODES;

    use super::{diff_hunks, explain, explain_text, registry_explain_coverage};

    #[test]
    fn registered_codes_have_explanations() {
        assert!(registry_explain_coverage());
        for code in REGISTERED_DIAGNOSTIC_CODES {
            let entry = explain(code);
            assert!(entry.known, "missing explain for {code}");
            assert!(entry.mode.is_some(), "{code} has no catalog mode");
            assert!(!entry.remediation.is_empty(), "{code} has no fix strategy");
            assert!(
                entry.wrong_example.is_some() == entry.right_example.is_some(),
                "{code} has only one of the two examples"
            );
            assert!(
                entry.wrong_example.is_some() || entry.produced_by.is_some(),
                "{code} says neither how to reproduce nor how it is produced"
            );
        }
    }

    /// Every code has its own entry: no two codes share a cause, except
    /// reserved codes, which have nothing to describe beyond being reserved.
    #[test]
    fn every_registered_code_has_a_unique_entry() {
        let mut by_summary = BTreeMap::<String, Vec<&str>>::new();
        let mut texts = BTreeMap::<String, &str>::new();
        for code in REGISTERED_DIAGNOSTIC_CODES {
            let entry = explain(code);
            let text = explain_text(&entry);
            assert!(
                texts.insert(text, code).is_none(),
                "{code} repeats another entry"
            );
            if entry.mode.as_deref() != Some("reserved") {
                by_summary.entry(entry.summary).or_default().push(code);
            }
        }
        let shared = by_summary
            .iter()
            .filter(|(_, codes)| codes.len() > 1)
            .map(|(summary, codes)| format!("{codes:?}: {summary}"))
            .collect::<Vec<_>>();
        assert!(
            shared.is_empty(),
            "codes share a cause:\n{}",
            shared.join("\n")
        );
    }

    /// The cases from the issue: each code explains itself, not its range.
    #[test]
    fn explanations_describe_the_code_not_its_range() {
        let protocol = explain("E2006");
        assert!(
            protocol.summary.contains("resource-protocol"),
            "{protocol:?}"
        );
        assert!(!protocol.summary.contains("not declared"), "{protocol:?}");

        let enum_match = explain("E1249");
        assert!(enum_match.summary.contains("`match`"), "{enum_match:?}");
        assert!(enum_match.title.starts_with("type checker diagnostic"));
        assert_eq!(
            enum_match.remediation[0],
            "Change the wrong example into the right one: insert `, B => 2`."
        );
        assert!(enum_match.remediation[1].contains("aic diag apply-fixes"));
        let text = explain_text(&enum_match);
        assert!(text.contains("wrong example:\n  enum E { A, B }"), "{text}");
        assert!(text.contains("right example:\n  enum E { A, B }"), "{text}");
    }

    #[test]
    fn described_codes_explain_how_they_are_produced() {
        let package = explain("E2101");
        assert_eq!(package.mode.as_deref(), Some("package"));
        assert!(package.wrong_example.is_none());
        assert!(package.produced_by.is_some());
        assert!(explain_text(&package).contains("produced by: "));

        let internal = explain("E5001");
        assert_eq!(internal.mode.as_deref(), Some("internal"));
        assert!(internal
            .remediation
            .iter()
            .any(|line| line.contains("compiler bug")));
        let meaning = internal
            .selfhost_meaning
            .as_deref()
            .expect("self-host alias");
        assert!(meaning.contains("const initializer"), "{meaning}");
        assert!(explain_text(&internal).contains("self-host meaning: "));
        assert!(explain("E1249").selfhost_meaning.is_none());
    }

    #[test]
    fn diff_hunks_render_minimal_edits() {
        assert_eq!(
            diff_hunks("fn main() -> Int { 1 $ 2 }", "fn main() -> Int { 1 + 2 }"),
            vec!["replace `$` with `+`"]
        );
        assert_eq!(
            diff_hunks("match e { A => 1 }", "match e { A => 1, B => 2 }"),
            vec!["insert `, B => 2`"]
        );
        assert_eq!(
            diff_hunks("struct S { #[1] x: Int }", "struct S { x: Int }"),
            vec!["remove `#[1]`"]
        );
        assert_eq!(
            diff_hunks("enum E ( A )", "enum E { A }"),
            vec!["replace `(` with `{`", "replace `)` with `}`"]
        );
        // String and char literals are single tokens; labels are not chars.
        assert_eq!(
            diff_hunks("let s = \"a b\"; 'x'", "let s = \"a c\"; 'x'"),
            vec!["replace `\"a b\"` with `\"a c\"`"]
        );
        assert_eq!(
            diff_hunks("loop { break 'outer }", "'outer: loop { break 'outer }"),
            vec!["insert `'outer:`"]
        );
        assert!(diff_hunks("same", "same").is_empty());
    }

    #[test]
    fn unknown_code_is_deterministic() {
        let unknown = format!("E{}{}{}{}", 9, 9, 9, 9);
        let a = explain(&unknown);
        let b = explain(&unknown.to_lowercase());
        assert!(!a.known);
        assert_eq!(a, b);
        assert!(a.summary.contains("not in the current diagnostic registry"));
        assert!(explain_text(&a).contains("unknown diagnostic code"));

        let invalid = explain("E12");
        assert!(!invalid.known);
        assert_eq!(invalid.title, "invalid diagnostic code format");
    }
}
