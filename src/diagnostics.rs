use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::span::Span;
use serde::{Deserialize, Serialize, Serializer};

use crate::diagnostic_reasoning::DiagnosticReasoning;
use crate::machine_paths::{canonical_machine_path_buf, normalize_separators_path};
use crate::package_loader::{source_text, Sources, ON_DISK};
use crate::toolchain::std_import_roots;
use crate::type_names::{shown_string, written};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Note,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticSpan {
    #[serde(serialize_with = "serialize_file")]
    pub file: String,
    /// Byte offset of the first byte of the span.
    pub start: usize,
    /// Byte offset just past the last byte of the span (exclusive).
    pub end: usize,
    #[serde(serialize_with = "serialize_label")]
    pub label: Option<String>,
    /// 1-based line of `start`. Filled by [`attach_line_columns`] when the
    /// source text is available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<usize>,
    /// 1-based column of `start`, counted in Unicode scalar values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_column: Option<usize>,
    /// 1-based line of `end`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<usize>,
    /// 1-based column of `end` (exclusive, like `end`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_column: Option<usize>,
}

/// The folders whose files have a shorter name, and what stands for each folder.
static SHORT_FOLDERS: OnceLock<Vec<(PathBuf, &'static str)>> = OnceLock::new();

/// From now on, the output has the name of a file from the current folder, and `std/` for the
/// folder of the standard library. The comparison of two compilers needs the same output in
/// each folder.
pub fn show_relative_paths() {
    SHORT_FOLDERS.get_or_init(|| {
        let here = (canonical_machine_path_buf(Path::new(".")), "");
        let of_std = std_import_roots().into_iter().map(|root| (root, "std"));
        let mut folders: Vec<_> = std::iter::once(here).chain(of_std).collect();
        // A folder can be inside of another one.
        folders.sort_by_key(|(folder, _)| std::cmp::Reverse(folder.as_os_str().len()));
        folders
    });
}

/// The name of `file` in the output, see [`show_relative_paths`].
pub(crate) fn shown_file(file: &str) -> Cow<'_, str> {
    let Some(folders) = SHORT_FOLDERS.get() else {
        return Cow::Borrowed(file);
    };
    let whole = canonical_machine_path_buf(Path::new(file));
    let mut inside = folders.iter().filter_map(|(folder, name)| {
        let rest = whole.strip_prefix(folder).ok()?;
        Some(normalize_separators_path(&Path::new(name).join(rest)))
    });
    inside.next().map_or(Cow::Borrowed(file), Cow::Owned)
}

/// A text of the output, such as a message, with the same short names in it.
pub fn short_paths_in(text: &str) -> Cow<'_, str> {
    match SHORT_FOLDERS.get() {
        Some(folders) => Cow::Owned(with_short_folders(text, folders)),
        None => Cow::Borrowed(text),
    }
}

fn with_short_folders(text: &str, folders: &[(PathBuf, &str)]) -> String {
    let mut text = text.to_string();
    for (folder, name) in folders.iter().filter(|(it, _)| it.parent().is_some()) {
        let folder = normalize_separators_path(folder);
        let mut shown = String::new();
        let mut rest = text.as_str();
        while let Some(at) = rest.find(&folder) {
            let after = &rest[at + folder.len()..];
            shown.push_str(&rest[..at]);
            match after.chars().next() {
                // `.../app/src/main.liy`
                Some('/') => {
                    shown.push_str(name);
                    rest = if name.is_empty() { &after[1..] } else { after };
                }
                // `.../app2` is another folder.
                Some(next) if next.is_alphanumeric() || "_-".contains(next) => {
                    shown.push_str(&folder);
                    rest = after;
                }
                _ => {
                    shown.push_str(if name.is_empty() { "." } else { name });
                    rest = after;
                }
            }
        }
        shown.push_str(rest);
        text = shown;
    }
    text
}

fn serialize_file<S: Serializer>(file: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&shown_file(file))
}

fn serialize_text<S: Serializer>(text: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&short_paths_in(text))
}

fn serialize_label<S: Serializer>(text: &Option<String>, to: S) -> Result<S::Ok, S::Error> {
    text.as_deref().map(short_paths_in).serialize(to)
}

fn serialize_texts<S: Serializer>(texts: &[String], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(texts.iter().map(|text| short_paths_in(text)))
}

/// Converts a byte offset into a 1-based `(line, column)` pair. Columns count
/// Unicode scalar values. Offsets past the end clamp to the end of `source`;
/// offsets inside a multi-byte character resolve to that character.
pub fn offset_to_line_col(source: &str, offset: usize) -> (usize, usize) {
    Lines::new(source).position(offset)
}

/// A source text with the starts of its lines, for many lookups.
pub(crate) struct Lines<'a> {
    source: &'a str,
    starts: Vec<usize>,
}

impl<'a> Lines<'a> {
    pub(crate) fn new(source: &'a str) -> Self {
        let breaks = source.match_indices('\n').map(|(index, _)| index + 1);
        Lines {
            source,
            starts: std::iter::once(0).chain(breaks).collect(),
        }
    }

    /// See [`offset_to_line_col`].
    pub(crate) fn position(&self, offset: usize) -> (usize, usize) {
        let mut offset = offset.min(self.source.len());
        while !self.source.is_char_boundary(offset) {
            offset -= 1;
        }
        let line = self.starts.partition_point(|start| *start <= offset);
        let before = &self.source[self.starts[line - 1]..offset];
        (line, before.chars().count() + 1)
    }
}

/// Fills `start_line`/`start_column`/`end_line`/`end_column` for spans in
/// `file` using the given source text. Spans that already have positions are
/// left unchanged.
pub fn attach_line_columns_with_source(diagnostics: &mut [Diagnostic], file: &str, source: &str) {
    let lines = Lines::new(source);
    for span in diagnostics
        .iter_mut()
        .flat_map(|diag| diag.spans.iter_mut())
        .filter(|span| span.file == file)
    {
        fill_span_position(span, &lines);
    }
}

/// Fills line/column positions for every span whose file can be read from
/// disk. Each file is read at most once. Spans of unreadable files keep only
/// their byte offsets.
pub fn attach_line_columns(diagnostics: &mut [Diagnostic]) {
    let spans = diagnostics.iter_mut().flat_map(|diag| &mut diag.spans);
    attach_positions(spans, &ON_DISK);
}

/// The same for spans that are not in a diagnostic, and with the text of `open`
/// for the files that have one there.
pub fn attach_positions<'a>(spans: impl Iterator<Item = &'a mut DiagnosticSpan>, open: &Sources) {
    let mut by_file: std::collections::BTreeMap<String, Vec<&mut DiagnosticSpan>> =
        std::collections::BTreeMap::new();
    for span in spans.filter(|span| span.start_line.is_none() && !span.file.is_empty()) {
        by_file.entry(span.file.clone()).or_default().push(span);
    }
    for (file, spans) in by_file {
        let Some(source) = source_text(open, &file) else {
            continue;
        };
        let lines = Lines::new(&source);
        for span in spans {
            fill_span_position(span, &lines);
        }
    }
}

/// Removes exact duplicate diagnostics, keeping the first occurrence and the
/// original order.
pub fn dedup_diagnostics(diagnostics: &mut Vec<Diagnostic>) {
    // Only two with the same code and message have to be compared as a whole.
    let mut seen: HashMap<(String, String), Vec<Diagnostic>> = HashMap::new();
    diagnostics.retain(|diag| {
        let key = (diag.code.clone(), diag.message.clone());
        let alike = seen.entry(key).or_default();
        let is_new = !alike.contains(diag);
        if is_new {
            alike.push(diag.clone());
        }
        is_new
    });
}

fn fill_span_position(span: &mut DiagnosticSpan, lines: &Lines) {
    if span.start_line.is_some() {
        return;
    }
    let (start_line, start_column) = lines.position(span.start);
    let (end_line, end_column) = lines.position(span.end.max(span.start));
    span.start_line = Some(start_line);
    span.start_column = Some(start_column);
    span.end_line = Some(end_line);
    span.end_column = Some(end_column);
}

/// How sure the compiler is that a fix is what the author means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    /// The program means the same with the fix. `liyana diag apply-fixes` applies it.
    #[default]
    Certain,
    /// One of several answers, such as a name that is only spelled alike. The reader
    /// decides.
    Guess,
}

impl Confidence {
    pub fn certain_if(is_certain: bool) -> Self {
        match is_certain {
            true => Self::Certain,
            false => Self::Guess,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedFix {
    #[serde(serialize_with = "serialize_text")]
    pub message: String,
    pub replacement: Option<String>,
    pub start: Option<usize>,
    pub end: Option<usize>,
    #[serde(default)]
    pub confidence: Confidence,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    #[serde(serialize_with = "serialize_text")]
    pub message: String,
    pub spans: Vec<DiagnosticSpan>,
    #[serde(serialize_with = "serialize_texts")]
    pub help: Vec<String>,
    pub suggested_fixes: Vec<SuggestedFix>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<Box<DiagnosticReasoning>>,
    /// The call that shows the error, when the compiler ran the function (`E4026` to
    /// `E4029`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried_call: Option<Box<TriedCall>>,
    /// What a note about a clause says, for `liyana review`. No other command shows it.
    #[serde(skip)]
    pub clause: Option<ClauseProof>,
}

/// Who proved a clause, and whether the program still checks it. The two do not depend on
/// each other: the program checks a clause that only the solver proved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ClauseProof {
    pub about: ClauseKind,
    pub proof: ProofMethod,
    pub runtime_check: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClauseKind {
    Requires,
    Ensures,
    /// The condition of a type.
    Invariant,
    /// The `requires` clause of a function, at a call of it.
    Call,
    /// The condition of a type, where the program makes a value.
    Value,
    /// `invariant` of a loop.
    LoopInvariant,
    /// `decreases` of a loop or of a function.
    Measure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofMethod {
    /// The compiler, in each check and each build.
    Compiler,
    /// `z3`, in `liyana check --solver`.
    Solver,
    None,
}

/// A call that the compiler ran to find an error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriedCall {
    pub function: String,
    pub arguments: Vec<TriedValue>,
    /// What the function returns, when it returns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// Why the call fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// An argument, with its value as the program writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriedValue {
    pub name: String,
    pub value: String,
}

/// An error that the user has to fix, in a manifest, a lockfile, a workspace or on the
/// computer that builds the program. A command reports the diagnostic and exits with 1; it
/// is no internal error.
#[derive(Debug, Clone)]
pub struct DiagnosticError(pub Box<Diagnostic>);

impl From<Diagnostic> for DiagnosticError {
    fn from(diagnostic: Diagnostic) -> Self {
        Self(Box::new(diagnostic))
    }
}

impl std::fmt::Display for DiagnosticError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "error[{}]: {}", self.0.code, self.0.message)
    }
}

impl std::error::Error for DiagnosticError {}

/// A text for the reader, with the types and the names of the program as it writes them.
pub(crate) fn shown_text(text: String) -> String {
    crate::fn_effects::in_source_form(shown_string(text))
}

impl Diagnostic {
    pub fn error(code: &str, message: impl Into<String>, file: &str, span: Span) -> Self {
        crate::diagnostic_codes::assert_registered(code);
        let mut diagnostic = Self {
            code: code.to_string(),
            severity: Severity::Error,
            message: shown_text(message.into()),
            spans: vec![DiagnosticSpan {
                file: file.to_string(),
                start: span.start,
                end: span.end,
                label: None,
                ..DiagnosticSpan::default()
            }],
            help: Vec::new(),
            suggested_fixes: Vec::new(),
            reasoning: None,
            tried_call: None,
            clause: None,
        };
        diagnostic.refresh_reasoning();
        diagnostic
    }

    pub fn warning(code: &str, message: impl Into<String>, file: &str, span: Span) -> Self {
        crate::diagnostic_codes::assert_registered(code);
        let mut diagnostic = Self {
            code: code.to_string(),
            severity: Severity::Warning,
            message: shown_text(message.into()),
            spans: vec![DiagnosticSpan {
                file: file.to_string(),
                start: span.start,
                end: span.end,
                label: None,
                ..DiagnosticSpan::default()
            }],
            help: Vec::new(),
            suggested_fixes: Vec::new(),
            reasoning: None,
            tried_call: None,
            clause: None,
        };
        diagnostic.refresh_reasoning();
        diagnostic
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        if let Some(first) = self.spans.first_mut() {
            first.label = Some(shown_text(label.into()));
        }
        self.refresh_reasoning();
        self
    }

    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help.push(shown_text(help.into()));
        self.refresh_reasoning();
        self
    }

    pub fn with_help_if(self, help: Option<String>) -> Self {
        match help {
            Some(help) => self.with_help(help),
            None => self,
        }
    }

    pub fn with_fix(mut self, mut fix: SuggestedFix) -> Self {
        fix.message = shown_text(fix.message);
        fix.replacement = (fix.replacement).map(|text| written(&text).into_owned());
        self.suggested_fixes.push(fix);
        self.refresh_reasoning();
        self
    }

    pub fn is_error(&self) -> bool {
        matches!(self.severity, Severity::Error)
    }

    pub fn refresh_reasoning(&mut self) {
        self.reasoning = crate::diagnostic_reasoning::derive_reasoning(self).map(Box::new);
    }
}

#[derive(Debug, Default, Clone)]
pub struct DiagnosticBag {
    diagnostics: Vec<Diagnostic>,
}

impl DiagnosticBag {
    pub fn new() -> Self {
        Self {
            diagnostics: Vec::new(),
        }
    }

    pub fn push(&mut self, diagnostic: Diagnostic) {
        self.diagnostics.push(diagnostic);
    }

    pub fn extend(&mut self, diagnostics: impl IntoIterator<Item = Diagnostic>) {
        self.diagnostics.extend(diagnostics);
    }

    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(Diagnostic::is_error)
    }

    pub fn into_vec(self) -> Vec<Diagnostic> {
        self.diagnostics
    }

    pub fn as_slice(&self) -> &[Diagnostic] {
        &self.diagnostics
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::{
        attach_line_columns, attach_line_columns_with_source, dedup_diagnostics,
        offset_to_line_col, with_short_folders, Diagnostic, DiagnosticSpan,
    };
    use crate::span::Span;

    #[test]
    fn short_folders_replace_whole_names_only() {
        let folders = [("/work/app/std".into(), "std"), ("/work/app".into(), "")];
        for (text, expected) in [
            (
                "'/work/app/src/main.liy' is wrong",
                "'src/main.liy' is wrong",
            ),
            ("/work/app/std/io.liy, /work/app/a.liy", "std/io.liy, a.liy"),
            ("/work/app/../http", "../http"),
            ("in /work/app", "in ."),
            ("'/work/app' and '/work/app/std'", "'.' and 'std'"),
            (
                "/work/app2/a.liy /work/app-b",
                "/work/app2/a.liy /work/app-b",
            ),
            ("nothing", "nothing"),
        ] {
            assert_eq!(with_short_folders(text, &folders), expected);
        }
    }

    #[test]
    fn offset_to_line_col_is_one_based_and_counts_characters() {
        let source = "fn a() {}\nlet é = 1;\n\nend";
        assert_eq!(offset_to_line_col(source, 0), (1, 1));
        assert_eq!(offset_to_line_col(source, 3), (1, 4));
        // Offset of the newline itself stays on line 1; the next byte starts line 2.
        assert_eq!(offset_to_line_col(source, 9), (1, 10));
        assert_eq!(offset_to_line_col(source, 10), (2, 1));
        // `é` is two bytes but one column.
        let e_offset = source.find('é').expect("e");
        assert_eq!(offset_to_line_col(source, e_offset), (2, 5));
        assert_eq!(offset_to_line_col(source, e_offset + 2), (2, 6));
        // An offset inside a multi-byte character resolves to that character.
        assert_eq!(offset_to_line_col(source, e_offset + 1), (2, 5));
        assert_eq!(offset_to_line_col(source, source.len()), (4, 4));
        // Offsets past the end clamp to the end of the source.
        assert_eq!(offset_to_line_col(source, source.len() + 50), (4, 4));
        assert_eq!(offset_to_line_col("", 7), (1, 1));
    }

    #[test]
    fn offset_to_line_col_treats_crlf_as_one_line_break() {
        let source = "a\r\nbc";
        assert_eq!(offset_to_line_col(source, 3), (2, 1));
        assert_eq!(offset_to_line_col(source, 4), (2, 2));
    }

    #[test]
    fn attach_with_source_fills_matching_file_only() {
        let mut diags = vec![
            Diagnostic::error("E1001", "x", "a.liy", Span::new(4, 9)),
            Diagnostic::error("E1001", "y", "b.liy", Span::new(0, 1)),
        ];
        attach_line_columns_with_source(&mut diags, "a.liy", "one\ntwo three\n");
        let span = &diags[0].spans[0];
        assert_eq!(
            (
                span.start_line,
                span.start_column,
                span.end_line,
                span.end_column
            ),
            (Some(2), Some(1), Some(2), Some(6))
        );
        assert_eq!(diags[1].spans[0].start_line, None);
    }

    #[test]
    fn attach_reads_files_and_skips_unreadable_paths() {
        let dir = tempdir().expect("tempdir");
        let file = dir.path().join("main.liy");
        fs::write(&file, "fn main() -> Int {\n  missing\n}\n").expect("write");
        let file = file.to_string_lossy().to_string();
        let mut diags = vec![
            Diagnostic::error("E1208", "unknown", &file, Span::new(21, 28)),
            Diagnostic::error(
                "E1208",
                "gone",
                "/definitely/missing/file.liy",
                Span::new(3, 4),
            ),
        ];
        diags[0].spans.push(DiagnosticSpan {
            file: file.clone(),
            start: 0,
            end: 2,
            label: Some("second".to_string()),
            ..DiagnosticSpan::default()
        });
        attach_line_columns(&mut diags);
        let first = &diags[0].spans[0];
        assert_eq!((first.start_line, first.start_column), (Some(2), Some(3)));
        assert_eq!((first.end_line, first.end_column), (Some(2), Some(10)));
        let second = &diags[0].spans[1];
        assert_eq!((second.start_line, second.start_column), (Some(1), Some(1)));
        assert_eq!(diags[1].spans[0].start_line, None);

        // Positions serialize next to byte offsets; missing ones are omitted.
        let json = serde_json::to_value(&diags).expect("json");
        assert_eq!(json[0]["spans"][0]["start_line"], 2);
        assert_eq!(json[0]["spans"][0]["end_column"], 10);
        assert!(json[1]["spans"][0].get("start_line").is_none());

        // Attaching again keeps existing positions, even if the file changed.
        fs::write(dir.path().join("main.liy"), "").expect("truncate");
        attach_line_columns(&mut diags);
        assert_eq!(diags[0].spans[0].start_line, Some(2));
    }

    #[test]
    fn spans_without_positions_still_deserialize() {
        let raw = r#"{"file":"a.liy","start":1,"end":2,"label":null}"#;
        let span: DiagnosticSpan = serde_json::from_str(raw).expect("span");
        assert_eq!(span.start_line, None);
    }

    #[test]
    fn dedup_keeps_first_occurrence_in_order() {
        let a = Diagnostic::error("E1001", "a", "x.liy", Span::new(1, 2));
        let b = Diagnostic::error("E1002", "b", "x.liy", Span::new(0, 1));
        let a_other_span = Diagnostic::error("E1001", "a", "x.liy", Span::new(5, 6));
        let mut diags = vec![
            a.clone(),
            b.clone(),
            a.clone(),
            a_other_span.clone(),
            b.clone(),
        ];
        dedup_diagnostics(&mut diags);
        assert_eq!(diags, vec![a, b, a_other_span]);
    }
}
