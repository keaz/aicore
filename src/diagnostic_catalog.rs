//! Rows of the diagnostic code catalog, `docs/errors/catalog.md`.
//!
//! The catalog has one Markdown table row per registered code:
//!
//! ```text
//! | `E1234` | Mode | Description | Trigger | Fix |
//! ```
//!
//! For the runnable modes (`check`, `warn-unused`, `build`) the trigger and
//! fix cells are single-file programs that `tests/diagnostic_catalog_tests.rs`
//! runs. The other modes describe in prose how the code is produced and
//! resolved. The catalog is compiled into the binary, so `aic explain` reads
//! the same text that the catalog test verifies.

use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The catalog, embedded at build time.
pub const CATALOG_MARKDOWN: &str = include_str!("../docs/errors/catalog.md");

/// Modes whose trigger and fix cells are programs.
pub const RUNNABLE_MODES: &[&str] = &["check", "warn-unused", "build"];
/// Modes whose trigger and fix cells are prose.
pub const DESCRIBED_MODES: &[&str] = &[
    "cli", "package", "selfhost", "internal", "reserved", "retired",
];

/// Heading of the table that lists the self-host meanings of codes that the
/// self-host compiler reuses with another meaning.
const SELFHOST_MEANINGS_HEADING: &str = "## Self-host meanings of shared codes";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogRow {
    /// 1-based line of the row in the catalog.
    pub line: usize,
    pub code: String,
    pub mode: String,
    pub description: String,
    /// The trigger cell as written (a code span for runnable modes).
    pub trigger: String,
    /// The fix cell as written (a code span for runnable modes).
    pub fix: String,
}

impl CatalogRow {
    pub fn is_runnable(&self) -> bool {
        RUNNABLE_MODES.contains(&self.mode.as_str())
    }

    /// The trigger program of a runnable row.
    pub fn trigger_program(&self) -> Option<&str> {
        program_of(&self.trigger)
    }

    /// The fixed program of a runnable row.
    pub fn fix_program(&self) -> Option<&str> {
        program_of(&self.fix)
    }
}

/// Splits a Markdown table row into cells. A `|` inside a code span or
/// escaped as `\|` belongs to the cell; `\|` is unescaped to `|`.
pub fn split_cells(line: &str) -> Option<Vec<String>> {
    let inner = line.trim().strip_prefix('|')?.strip_suffix('|')?;
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut in_code = false;
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                current.push('|');
            }
            '`' => {
                in_code = !in_code;
                current.push(ch);
            }
            '|' if !in_code => cells.push(std::mem::take(&mut current).trim().to_string()),
            _ => current.push(ch),
        }
    }
    cells.push(current.trim().to_string());
    Some(cells)
}

/// Whether `cell` is exactly a code span holding a code such as `E1234`.
pub fn is_code_cell(cell: &str) -> bool {
    let bytes = cell.as_bytes();
    bytes.len() == 7
        && bytes[0] == b'`'
        && bytes[6] == b'`'
        && bytes[1] == b'E'
        && bytes[2..6].iter().all(u8::is_ascii_digit)
}

/// The program inside a cell that is exactly one code span.
pub fn program_of(cell: &str) -> Option<&str> {
    let program = cell.strip_prefix('`')?.strip_suffix('`')?;
    (!program.contains('`') && !program.trim().is_empty()).then_some(program)
}

/// Parses every row of the main catalog table (rows before the self-host
/// meanings section whose first cell is a code). Returns the rows and the
/// format problems found on the way.
pub fn parse_catalog(text: &str) -> (Vec<CatalogRow>, Vec<String>) {
    let mut rows = Vec::new();
    let mut problems = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line_no = index + 1;
        if line.trim_start().starts_with(SELFHOST_MEANINGS_HEADING) {
            break;
        }
        let Some(cells) = split_cells(line) else {
            continue;
        };
        if !cells.first().is_some_and(|cell| is_code_cell(cell)) {
            continue;
        }
        if cells.len() != 5 {
            problems.push(format!(
                "line {line_no}: expected 5 cells (code, mode, description, trigger, fix), found {}",
                cells.len()
            ));
            continue;
        }
        let mut cells = cells.into_iter();
        let mut next = || cells.next().expect("five cells");
        rows.push(CatalogRow {
            line: line_no,
            code: next().trim_matches('`').to_string(),
            mode: next(),
            description: next(),
            trigger: next(),
            fix: next(),
        });
    }
    (rows, problems)
}

/// Parses the self-host meanings table: `| `E5001` | meaning |` rows after
/// the self-host meanings heading.
pub fn parse_selfhost_meanings(text: &str) -> BTreeMap<String, String> {
    let mut meanings = BTreeMap::new();
    let mut in_section = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("## ") {
            in_section = trimmed.starts_with(SELFHOST_MEANINGS_HEADING);
            continue;
        }
        if !in_section {
            continue;
        }
        let Some(cells) = split_cells(line) else {
            continue;
        };
        if let [code, meaning] = cells.as_slice() {
            if is_code_cell(code) {
                meanings.insert(code.trim_matches('`').to_string(), meaning.clone());
            }
        }
    }
    meanings
}

fn rows_by_code() -> &'static BTreeMap<String, CatalogRow> {
    static ROWS: OnceLock<BTreeMap<String, CatalogRow>> = OnceLock::new();
    ROWS.get_or_init(|| {
        parse_catalog(CATALOG_MARKDOWN)
            .0
            .into_iter()
            .map(|row| (row.code.clone(), row))
            .collect()
    })
}

fn selfhost_meanings() -> &'static BTreeMap<String, String> {
    static MEANINGS: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    MEANINGS.get_or_init(|| parse_selfhost_meanings(CATALOG_MARKDOWN))
}

/// The catalog row of `code` (for example `E1249`), if the catalog has one.
pub fn catalog_row(code: &str) -> Option<&'static CatalogRow> {
    rows_by_code().get(code)
}

/// What `code` means in the self-host compiler, when that compiler reuses
/// the code with another meaning.
pub fn selfhost_meaning(code: &str) -> Option<&'static str> {
    selfhost_meanings().get(code).map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::{catalog_row, parse_catalog, parse_selfhost_meanings, program_of, split_cells};

    #[test]
    fn split_cells_keeps_pipes_in_code_spans_and_unescapes_them() {
        let cells = split_cells("| `E1` | check | a \\| b | `x \\|\\| y` | `z` |").expect("row");
        assert_eq!(cells, vec!["`E1`", "check", "a | b", "`x || y`", "`z`"]);
        assert_eq!(program_of("`x || y`"), Some("x || y"));
        assert_eq!(program_of("prose"), None);
        assert_eq!(program_of("`a` and `b`"), None);
    }

    #[test]
    fn parse_catalog_reports_rows_with_the_wrong_cell_count() {
        let text = "| `E0001` | check | too few |\n| `E0004` | check | Bad. | `fn main() -> Int { 0 }` | `fn main() -> Int { 1 }` |\n";
        let (rows, problems) = parse_catalog(text);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].code, "E0004");
        assert_eq!(rows[0].line, 2);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].starts_with("line 1:"), "{problems:?}");
    }

    #[test]
    fn selfhost_meanings_come_from_their_own_section() {
        let text = "| `E5001` | internal | Rust. | a | b |\n## Self-host meanings of shared codes\n\n| Code | Self-host meaning |\n|---|---|\n| `E5001` | Const initializer. |\n## Next\n| `E5002` | ignored |\n";
        let (rows, _) = parse_catalog(text);
        assert_eq!(rows.len(), 1);
        let meanings = parse_selfhost_meanings(text);
        assert_eq!(meanings.len(), 1);
        assert_eq!(meanings["E5001"], "Const initializer.");
    }

    #[test]
    fn embedded_catalog_has_rows() {
        let row = catalog_row("E1249").expect("E1249 row");
        assert_eq!(row.mode, "check");
        assert!(row.trigger_program().is_some());
        assert!(row.fix_program().is_some());
    }
}
