use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use serde::{Deserialize, Serialize};

use crate::diagnostics::{Confidence, Diagnostic, Severity, SuggestedFix};

const SAFE_FIX_CODES: &[&str] = &[
    "E0001", "E0008", "E1006", "E1024", "E1033", "E1034", "E1041", "E1044", "E1062", "E1108",
    "E1208", "E1213", "E1214", "E1218", "E1228", "E1229", "E1230", "E1231", "E1232", "E1242",
    "E1246", "E1247", "E1248", "E1249", "E1290", "E1300", "E1301", "E1304", "E1313", "E1322",
    "E1323", "E1324", "E1325", "E1326", "E1345", "E1377", "E2001", "E2005", "E2009", "E2016",
    "E2021", "E2030", "E2102", "E6004", "E6006", "E6008",
];
const FIX_PROTOCOL_VERSION: &str = "1.0";

/// Whether `liyana diag apply-fixes` applies the suggested fixes of `code`.
pub fn applies_fixes_for(code: &str) -> bool {
    SAFE_FIX_CODES.contains(&code)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixEdit {
    pub file: String,
    pub start: usize,
    pub end: usize,
    pub replacement: String,
    pub message: String,
}

/// Why `apply-fixes` left a diagnostic unfixed.
pub const SKIP_NO_FIX: &str = "no-fix";
pub const SKIP_UNSAFE_FIX: &str = "unsafe-fix";
pub const SKIP_GUESS: &str = "guess";
pub const SKIP_CONFLICT: &str = "conflict";

/// An error or warning that a fix run does not fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedFix {
    pub code: String,
    pub message: String,
    pub file: Option<String>,
    pub start: Option<usize>,
    pub end: Option<usize>,
    /// `no-fix`: the diagnostic has no machine-applicable fix (none, or one
    /// without a source range). `unsafe-fix`: its code is not on the list
    /// of fixes that `apply-fixes` applies. `guess`: each of its fixes is only one of
    /// several answers. `conflict`: its edits overlap another fix, so the run wrote
    /// nothing.
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixResponse {
    pub protocol_version: String,
    pub phase: String,
    pub mode: String,
    /// False when an edit conflicts, or when the input has errors and the
    /// run applies no edit.
    pub ok: bool,
    pub files_changed: Vec<String>,
    pub applied_edits: Vec<FixEdit>,
    pub conflicts: Vec<FixEdit>,
    /// Edits written (`apply`) or that `apply` would write (`dry-run`).
    /// Zero when a conflict stops the run.
    pub applied_count: usize,
    /// Number of entries in `skipped`.
    pub skipped_count: usize,
    pub skipped: Vec<SkippedFix>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CandidateEdit {
    file: String,
    start: usize,
    end: usize,
    replacement: String,
    message: String,
    code: String,
    /// Index of the diagnostic the edit comes from.
    diagnostic: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixPlan {
    pub applied_edits: Vec<FixEdit>,
    pub conflicts: Vec<FixEdit>,
    /// Errors and warnings that the planned edits do not fix.
    pub skipped: Vec<SkippedFix>,
}

pub fn collect_safe_fix_plan(diagnostics: &[Diagnostic]) -> FixPlan {
    let mut candidates = diagnostics
        .iter()
        .enumerate()
        .flat_map(|(index, diag)| {
            let Some(primary_span) = diag.spans.first() else {
                return Vec::new();
            };
            if !SAFE_FIX_CODES.contains(&diag.code.as_str()) {
                return Vec::new();
            }
            let fixes = diag.suggested_fixes.iter();
            fixes
                .filter(|fix| fix.confidence == Confidence::Certain)
                .filter_map(|fix| {
                    candidate_fix_from_diagnostic(primary_span.file.as_str(), index, diag, fix)
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut conflicted = BTreeSet::new();

    candidates.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then(a.start.cmp(&b.start))
            .then(a.end.cmp(&b.end))
            .then(a.replacement.cmp(&b.replacement))
            .then(a.message.cmp(&b.message))
            .then(a.code.cmp(&b.code))
    });

    let mut accepted: Vec<CandidateEdit> = Vec::new();
    let mut conflicts = Vec::new();

    for candidate in candidates {
        let duplicate = accepted.iter().any(|existing| {
            existing.file == candidate.file
                && existing.start == candidate.start
                && existing.end == candidate.end
                && existing.replacement == candidate.replacement
        });
        if duplicate {
            continue;
        }

        if let Some(existing) = accepted.iter_mut().find(|existing| {
            existing.file == candidate.file
                && existing.start == candidate.start
                && existing.end == candidate.end
                && existing.start == existing.end
                && candidate.start == candidate.end
        }) {
            if try_merge_effect_and_capability_insert(existing, &candidate) {
                continue;
            }
            if try_merge_import_insert(existing, &candidate) {
                continue;
            }
        }

        let conflict_with = accepted.iter().find(|existing| {
            existing.file == candidate.file
                && ranges_conflict(existing.start, existing.end, candidate.start, candidate.end)
        });
        if let Some(existing) = conflict_with {
            conflicted.insert(candidate.diagnostic);
            conflicts.push(FixEdit {
                file: candidate.file,
                start: candidate.start,
                end: candidate.end,
                replacement: candidate.replacement,
                message: format!(
                    "{} (conflicts with {} at {}..{})",
                    candidate.message, existing.code, existing.start, existing.end
                ),
            });
            continue;
        }
        accepted.push(candidate);
    }

    let applied_edits = accepted
        .into_iter()
        .map(|candidate| FixEdit {
            file: candidate.file,
            start: candidate.start,
            end: candidate.end,
            replacement: candidate.replacement,
            message: candidate.message,
        })
        .collect::<Vec<_>>();

    let skipped = diagnostics
        .iter()
        .enumerate()
        .filter(|(_, diag)| !matches!(diag.severity, Severity::Note))
        .filter_map(|(index, diag)| {
            let has_place = |fix: &&SuggestedFix| {
                fix.start.is_some() && fix.end.is_some() && fix.replacement.is_some()
            };
            let mut fixes = diag.suggested_fixes.iter().filter(has_place).peekable();
            let reason = if conflicted.contains(&index) {
                SKIP_CONFLICT
            } else if fixes.peek().is_none() {
                SKIP_NO_FIX
            } else if !SAFE_FIX_CODES.contains(&diag.code.as_str()) {
                SKIP_UNSAFE_FIX
            } else if fixes.all(|fix| fix.confidence == Confidence::Guess) {
                SKIP_GUESS
            } else {
                return None;
            };
            Some(skipped_fix(diag, reason))
        })
        .collect();

    FixPlan {
        applied_edits,
        conflicts,
        skipped,
    }
}

fn skipped_fix(diag: &Diagnostic, reason: &str) -> SkippedFix {
    let span = diag.spans.first();
    SkippedFix {
        code: diag.code.clone(),
        message: diag.message.clone(),
        file: span.map(|span| span.file.clone()),
        start: span.map(|span| span.start),
        end: span.map(|span| span.end),
        reason: reason.to_string(),
    }
}

pub fn apply_safe_fixes(diagnostics: &[Diagnostic], dry_run: bool) -> anyhow::Result<FixResponse> {
    let mut plan = collect_safe_fix_plan(diagnostics);
    let blocked = !plan.conflicts.is_empty();
    if blocked {
        // A conflict stops the whole run, so the planned edits are not
        // written either: their diagnostics stay unfixed.
        let listed = plan
            .skipped
            .iter()
            .map(|skip| {
                (
                    skip.code.clone(),
                    skip.start,
                    skip.end,
                    skip.message.clone(),
                )
            })
            .collect::<BTreeSet<_>>();
        for diag in diagnostics
            .iter()
            .filter(|diag| !matches!(diag.severity, Severity::Note))
        {
            let skip = skipped_fix(diag, SKIP_CONFLICT);
            let key = (
                skip.code.clone(),
                skip.start,
                skip.end,
                skip.message.clone(),
            );
            if !listed.contains(&key) {
                plan.skipped.push(skip);
            }
        }
    }
    let applied_count = if blocked { 0 } else { plan.applied_edits.len() };
    let has_errors = diagnostics.iter().any(Diagnostic::is_error);

    let files_changed = if dry_run || !plan.conflicts.is_empty() {
        let mut files = plan
            .applied_edits
            .iter()
            .map(|edit| edit.file.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        files.sort();
        files
    } else {
        apply_edits_to_files(&plan.applied_edits)?
    };

    Ok(FixResponse {
        protocol_version: FIX_PROTOCOL_VERSION.to_string(),
        phase: "fix".to_string(),
        mode: if dry_run {
            "dry-run".to_string()
        } else {
            "apply".to_string()
        },
        ok: !blocked && (applied_count > 0 || !has_errors),
        files_changed,
        applied_edits: plan.applied_edits,
        conflicts: plan.conflicts,
        applied_count,
        skipped_count: plan.skipped.len(),
        skipped: plan.skipped,
        diagnostics: diagnostics.to_vec(),
    })
}

pub fn apply_text_edits(source: &str, edits: &[FixEdit]) -> anyhow::Result<String> {
    let mut ordered = edits.to_vec();
    ordered.sort_by(|a, b| b.start.cmp(&a.start).then(b.end.cmp(&a.end)));

    let mut output = source.to_string();
    for edit in ordered {
        if edit.end < edit.start {
            anyhow::bail!(
                "invalid edit range {}..{} for {}",
                edit.start,
                edit.end,
                edit.file
            );
        }
        if edit.end > output.len() {
            anyhow::bail!(
                "edit out of bounds {}..{} for {} (len={})",
                edit.start,
                edit.end,
                edit.file,
                output.len()
            );
        }
        if !output.is_char_boundary(edit.start) || !output.is_char_boundary(edit.end) {
            anyhow::bail!(
                "edit range {}..{} is not UTF-8 boundary for {}",
                edit.start,
                edit.end,
                edit.file
            );
        }
        output.replace_range(edit.start..edit.end, &edit.replacement);
    }

    Ok(output)
}

fn apply_edits_to_files(edits: &[FixEdit]) -> anyhow::Result<Vec<String>> {
    let mut by_file = BTreeMap::<String, Vec<FixEdit>>::new();
    for edit in edits {
        by_file
            .entry(edit.file.clone())
            .or_default()
            .push(edit.clone());
    }

    let mut changed = Vec::new();
    for (file, file_edits) in by_file {
        let source = fs::read_to_string(&file)?;
        let rewritten = apply_text_edits(&source, &file_edits)?;
        if rewritten != source {
            fs::write(&file, rewritten)?;
            changed.push(file);
        }
    }

    changed.sort();
    changed.dedup();
    Ok(changed)
}

fn candidate_fix_from_diagnostic(
    file: &str,
    diagnostic: usize,
    diag: &Diagnostic,
    fix: &SuggestedFix,
) -> Option<CandidateEdit> {
    let start = fix.start?;
    let end = fix.end?;
    let replacement = fix.replacement.clone()?;

    if end < start || file.is_empty() {
        return None;
    }

    Some(CandidateEdit {
        file: file.to_string(),
        start,
        end,
        replacement,
        message: fix.message.clone(),
        code: diag.code.clone(),
        diagnostic,
    })
}

fn ranges_conflict(start_a: usize, end_a: usize, start_b: usize, end_b: usize) -> bool {
    if start_a == end_a && start_b == end_b {
        return start_a == start_b;
    }
    if start_a == end_a {
        return start_b <= start_a && start_a < end_b;
    }
    if start_b == end_b {
        return start_a <= start_b && start_b < end_a;
    }
    start_a < end_b && start_b < end_a
}

/// Lines of an inserted import block (`import a;\nimport b;\n`), and
/// whether it starts with a newline. `None` for any other replacement.
fn import_insert_lines(replacement: &str) -> Option<(bool, Vec<String>)> {
    let leading_newline = replacement.starts_with('\n');
    let lines = replacement
        .trim_matches('\n')
        .split('\n')
        .map(str::to_string)
        .collect::<Vec<_>>();
    let all_imports = !lines.is_empty()
        && lines
            .iter()
            .all(|line| line.starts_with("import ") && line.ends_with(';'));
    all_imports.then_some((leading_newline, lines))
}

/// Several fixes may insert an `import` at the same offset (one per missing
/// module). Merges them into one insertion with each import once.
fn try_merge_import_insert(existing: &mut CandidateEdit, candidate: &CandidateEdit) -> bool {
    let (Some((existing_newline, mut lines)), Some((candidate_newline, candidate_lines))) = (
        import_insert_lines(&existing.replacement),
        import_insert_lines(&candidate.replacement),
    ) else {
        return false;
    };
    for line in candidate_lines {
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    existing.replacement = format!(
        "{}{}\n",
        if existing_newline || candidate_newline {
            "\n"
        } else {
            ""
        },
        lines.join("\n")
    );
    existing.message = format!("add {}", lines.join(" "));
    true
}

fn try_merge_effect_and_capability_insert(
    existing: &mut CandidateEdit,
    candidate: &CandidateEdit,
) -> bool {
    if !is_effect_capability_fix_code(&existing.code)
        || !is_effect_capability_fix_code(&candidate.code)
    {
        return false;
    }

    let existing_effect = extract_named_clause(&existing.replacement, "effects");
    let existing_capability = extract_named_clause(&existing.replacement, "capabilities");
    let candidate_effect = extract_named_clause(&candidate.replacement, "effects");
    let candidate_capability = extract_named_clause(&candidate.replacement, "capabilities");

    if existing_effect.is_none()
        && existing_capability.is_none()
        && candidate_effect.is_none()
        && candidate_capability.is_none()
    {
        return false;
    }

    let effect_clause = candidate_effect.or(existing_effect);
    let capability_clause = candidate_capability.or(existing_capability);
    let mut parts = Vec::new();
    if let Some(effect) = effect_clause {
        parts.push(effect);
    }
    if let Some(capability) = capability_clause {
        parts.push(capability);
    }
    if parts.is_empty() {
        return false;
    }

    let leading_space =
        existing.replacement.starts_with(' ') || candidate.replacement.starts_with(' ');
    let trailing_space =
        existing.replacement.ends_with(' ') || candidate.replacement.ends_with(' ');

    let mut merged = parts.join(" ");
    if leading_space {
        merged = format!(" {merged}");
    }
    if trailing_space {
        merged.push(' ');
    }
    existing.replacement = merged;
    true
}

fn is_effect_capability_fix_code(code: &str) -> bool {
    matches!(code, "E1108" | "E2001" | "E2005" | "E2009")
}

fn extract_named_clause(text: &str, keyword: &str) -> Option<String> {
    let idx = text.find(keyword)?;
    let bytes = text.as_bytes();
    let mut cursor = idx + keyword.len();
    while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
        cursor += 1;
    }
    if cursor >= bytes.len() || bytes[cursor] != b'{' {
        return None;
    }
    let mut end = cursor + 1;
    while end < bytes.len() && bytes[end] != b'}' {
        end += 1;
    }
    if end >= bytes.len() {
        return None;
    }
    Some(text[idx..=end].trim().to_string())
}

#[cfg(test)]
mod tests {
    use crate::{
        diagnostics::{Confidence, SuggestedFix},
        span::Span,
    };

    use super::{
        apply_safe_fixes, apply_text_edits, collect_safe_fix_plan, FixEdit, SKIP_CONFLICT,
        SKIP_NO_FIX, SKIP_UNSAFE_FIX,
    };

    fn make_diag(
        code: &str,
        file: &str,
        start: usize,
        end: usize,
        replacement: Option<&str>,
    ) -> crate::diagnostics::Diagnostic {
        crate::diagnostics::Diagnostic::error(code, "fix me", file, Span::new(start, end)).with_fix(
            SuggestedFix {
                message: format!("apply {}", code),
                replacement: replacement.map(str::to_string),
                start: Some(start),
                end: Some(end),
                confidence: Confidence::Certain,
            },
        )
    }

    #[test]
    fn import_insertions_at_one_offset_merge_without_duplicates() {
        let diagnostics = vec![
            make_diag("E1218", "a.liy", 0, 0, Some("import std.io;\n")),
            make_diag("E1228", "a.liy", 0, 0, Some("import std.string;\n")),
            make_diag("E1218", "a.liy", 0, 0, Some("import std.io;\n")),
            make_diag("E1218", "a.liy", 5, 9, Some("println_str")),
        ];
        let plan = collect_safe_fix_plan(&diagnostics);
        assert!(plan.conflicts.is_empty(), "{:#?}", plan.conflicts);
        assert_eq!(plan.applied_edits.len(), 2);
        assert_eq!(
            plan.applied_edits[0].replacement,
            "import std.io;\nimport std.string;\n"
        );
        // A non-import insertion at the same offset still conflicts.
        let diagnostics = vec![
            make_diag("E1218", "a.liy", 0, 0, Some("import std.io;\n")),
            make_diag("E1062", "a.liy", 0, 0, Some(";")),
        ];
        assert_eq!(collect_safe_fix_plan(&diagnostics).conflicts.len(), 1);
    }

    #[test]
    fn plan_is_deterministic_and_filters_to_safe_codes() {
        let diagnostics = vec![
            make_diag("E2003", "a.liy", 1, 1, Some(";")),
            make_diag("E1033", "b.liy", 4, 4, Some(";")),
            make_diag("E1062", "a.liy", 2, 2, Some(";")),
            make_diag("E1041", "a.liy", 0, 1, Some("0")),
        ];

        let first = collect_safe_fix_plan(&diagnostics);
        let second = collect_safe_fix_plan(&diagnostics);
        assert_eq!(first, second);
        assert_eq!(first.applied_edits.len(), 3);
        assert!(first.conflicts.is_empty());
        assert_eq!(first.applied_edits[0].file, "a.liy");
        assert_eq!(first.applied_edits[1].file, "a.liy");
        assert_eq!(first.applied_edits[2].file, "b.liy");
    }

    #[test]
    fn conflict_detection_is_actionable() {
        let diagnostics = vec![
            make_diag("E1033", "conflict.liy", 10, 12, Some("aa")),
            make_diag("E1062", "conflict.liy", 11, 13, Some("bb")),
        ];

        let plan = collect_safe_fix_plan(&diagnostics);
        assert_eq!(plan.applied_edits.len(), 1);
        assert_eq!(plan.conflicts.len(), 1);
        assert!(plan.conflicts[0].message.contains("conflicts with"));
    }

    #[test]
    fn unused_warning_fix_codes_are_treated_as_safe() {
        let diagnostics = vec![
            make_diag("E6004", "main.liy", 0, 12, Some("")),
            make_diag("E6006", "main.liy", 22, 29, Some("_unused")),
        ];

        let plan = collect_safe_fix_plan(&diagnostics);
        assert_eq!(plan.applied_edits.len(), 2);
        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn duplicate_effect_fixes_are_coalesced() {
        let diagnostics = vec![
            make_diag("E2001", "main.liy", 30, 30, Some(" effects { io }")),
            make_diag("E2005", "main.liy", 30, 30, Some(" effects { io }")),
        ];

        let plan = collect_safe_fix_plan(&diagnostics);
        assert_eq!(plan.applied_edits.len(), 1);
        assert!(plan.conflicts.is_empty());
    }

    #[test]
    fn effect_and_capability_insertions_are_merged_for_one_pass_fix() {
        let diagnostics = vec![
            make_diag("E2001", "main.liy", 30, 30, Some(" effects { io }")),
            make_diag("E2009", "main.liy", 30, 30, Some(" capabilities { io }")),
        ];

        let plan = collect_safe_fix_plan(&diagnostics);
        assert_eq!(plan.applied_edits.len(), 1);
        assert!(plan.conflicts.is_empty());
        assert!(
            plan.applied_edits[0]
                .replacement
                .contains("effects { io } capabilities { io }"),
            "replacement={}",
            plan.applied_edits[0].replacement
        );
    }

    #[test]
    fn text_edit_application_is_stable() {
        let edits = vec![
            FixEdit {
                file: "x.liy".to_string(),
                start: 3,
                end: 3,
                replacement: "!".to_string(),
                message: "append".to_string(),
            },
            FixEdit {
                file: "x.liy".to_string(),
                start: 1,
                end: 2,
                replacement: "Z".to_string(),
                message: "replace".to_string(),
            },
        ];

        let rewritten = apply_text_edits("abc", &edits).expect("apply edits");
        assert_eq!(rewritten, "aZc!");
    }

    #[test]
    fn apply_mode_writes_when_non_conflicting() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("main.liy");
        let source = "module m.main;\nfn main() -> Int {\n    let x = 1\n    x\n}\n";
        std::fs::write(&file, source).expect("write source");

        let insert_at = source
            .find("\n    x")
            .expect("find insertion point")
            .saturating_sub(0);
        let diagnostics = vec![crate::diagnostics::Diagnostic::error(
            "E1033",
            "expected ';' after let binding",
            &file.to_string_lossy(),
            Span::new(insert_at, insert_at),
        )
        .with_fix(SuggestedFix {
            message: "insert ';' after let binding".to_string(),
            replacement: Some(";".to_string()),
            start: Some(insert_at),
            end: Some(insert_at),
            confidence: Confidence::Certain,
        })];

        let response = apply_safe_fixes(&diagnostics, false).expect("apply fixes");
        assert!(response.ok);
        assert_eq!(response.mode, "apply");
        assert_eq!(
            response.files_changed,
            vec![file.to_string_lossy().to_string()]
        );

        let rewritten = std::fs::read_to_string(&file).expect("read rewritten");
        assert!(rewritten.contains("let x = 1;"));
    }

    #[test]
    fn dry_run_counts_applied_and_skipped_diagnostics() {
        let diagnostics = vec![
            make_diag("E1033", "main.liy", 10, 10, Some(";")),
            // An error without a fix, one whose code is not safe to apply,
            // and a note (never counted).
            crate::diagnostics::Diagnostic::error("E1214", "no fix", "main.liy", Span::new(20, 25)),
            make_diag("E2100", "main.liy", 30, 30, Some("x")),
            {
                let mut note = crate::diagnostics::Diagnostic::warning(
                    "E4003",
                    "residual",
                    "main.liy",
                    Span::new(1, 2),
                );
                note.severity = crate::diagnostics::Severity::Note;
                note
            },
        ];
        let response = apply_safe_fixes(&diagnostics, true).expect("dry run");
        assert!(response.ok);
        assert_eq!(response.applied_count, 1);
        assert_eq!(response.skipped_count, 2);
        let reasons = response
            .skipped
            .iter()
            .map(|skip| (skip.code.as_str(), skip.reason.as_str()))
            .collect::<Vec<_>>();
        assert_eq!(
            reasons,
            vec![("E1214", SKIP_NO_FIX), ("E2100", SKIP_UNSAFE_FIX)]
        );
        assert_eq!(response.skipped[0].start, Some(20));
        assert_eq!(response.skipped[0].file.as_deref(), Some("main.liy"));
    }

    #[test]
    fn run_that_applies_nothing_to_erroneous_input_is_not_ok() {
        let diagnostics = vec![crate::diagnostics::Diagnostic::error(
            "E1214",
            "no fix",
            "main.liy",
            Span::new(3, 4),
        )];
        let response = apply_safe_fixes(&diagnostics, true).expect("dry run");
        assert!(!response.ok);
        assert_eq!(response.applied_count, 0);
        assert_eq!(response.skipped_count, 1);
        assert_eq!(response.skipped[0].reason, SKIP_NO_FIX);

        // A fix without a source range is not machine-applicable.
        let rangeless = vec![crate::diagnostics::Diagnostic::error(
            "E1247",
            "missing arm",
            "main.liy",
            Span::new(3, 4),
        )
        .with_fix(SuggestedFix {
            message: "insert arm".to_string(),
            replacement: Some("None => 0,".to_string()),
            start: None,
            end: None,
            confidence: Confidence::Certain,
        })];
        let response = apply_safe_fixes(&rangeless, true).expect("dry run");
        assert!(!response.ok);
        assert_eq!(response.skipped[0].reason, SKIP_NO_FIX);
    }

    #[test]
    fn clean_or_warning_only_input_is_ok_without_edits() {
        let response = apply_safe_fixes(&[], true).expect("dry run");
        assert!(response.ok);
        assert_eq!((response.applied_count, response.skipped_count), (0, 0));

        let warnings = vec![crate::diagnostics::Diagnostic::warning(
            "E6001",
            "deprecated",
            "main.liy",
            Span::new(0, 1),
        )];
        let response = apply_safe_fixes(&warnings, true).expect("dry run");
        assert!(response.ok);
        assert_eq!(response.applied_count, 0);
        assert_eq!(response.skipped_count, 1);
    }

    #[test]
    fn conflict_stops_the_run_and_marks_every_diagnostic_skipped() {
        let diagnostics = vec![
            make_diag("E1033", "main.liy", 10, 14, Some("a")),
            make_diag("E1034", "main.liy", 12, 16, Some("b")),
            make_diag("E1041", "main.liy", 40, 40, Some(";")),
        ];
        let response = apply_safe_fixes(&diagnostics, true).expect("dry run");
        assert!(!response.ok);
        assert_eq!(response.conflicts.len(), 1);
        assert_eq!(response.applied_count, 0);
        assert_eq!(response.skipped_count, 3);
        assert!(response
            .skipped
            .iter()
            .all(|skip| skip.reason == SKIP_CONFLICT));
    }
}
