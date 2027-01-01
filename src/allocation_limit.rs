//! `#[allocation_limit(N)]`: a test that fails when it requests more than `N` bytes of heap
//! memory.
//!
//! `liyana test` runs such a test in a program that counts its memory operations (see
//! [`crate::count_memory`]) and compares the counts with the limit. So a limit says something
//! about this one run, with the arguments of the test. It proves nothing about others: ADR
//! 0004 says why there is no limit that the compiler proves.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::diagnostics::Diagnostic;
use crate::driver::diagnostics_pretty;
use crate::span::Span;
use crate::test_functions::PROGRAM_MAIN;

/// The name of the attribute.
pub(crate) const ALLOCATION_LIMIT: &str = "allocation_limit";

/// The attribute is on something that is no test, its number is wrong, or it is there twice.
pub(crate) const WRONG_LIMIT: &str = "E1387";
/// The test requested more bytes than its limit.
const EXCEEDED: &str = "E1388";
/// Nobody knows how much the test requested.
const NOT_COUNTED: &str = "E1389";

/// How many places a report names.
const PLACES: usize = 3;

/// The attribute of a test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AllocationLimit {
    pub(crate) bytes: u64,
    /// The attribute in the file.
    pub(crate) span: Span,
}

/// What a test with a limit requested.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Allocations {
    /// The number in the attribute.
    pub limit_bytes: u64,
    /// The bytes of all new blocks, and of all blocks that got another size. Memory of the
    /// runtime for itself is not in it, and a `free` takes nothing away.
    pub requested_bytes: u64,
    /// `false` when other threads still ran at the end of the test, so there can be more
    /// requests than these.
    pub complete: bool,
    /// The places in the source with the most bytes, the largest one first.
    pub places: Vec<AllocationPlace>,
}

/// A place in the source that requested memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllocationPlace {
    /// Starts at the folder of the project. A file of `std` starts with `std/`.
    pub file: String,
    pub line: u64,
    pub column: u64,
    pub function: String,
    pub bytes: u64,
}

/// The counts of a run, as the runtime writes them. See `memory-counts.schema.json`.
#[derive(Deserialize)]
struct Report {
    complete: bool,
    incomplete_reasons: Vec<String>,
    /// `None` when the program did not come to its end.
    unattributed: Option<Parts>,
    places: Option<Vec<ReportPlace>>,
}

#[derive(Deserialize)]
struct ReportPlace {
    place: Position,
    #[serde(flatten)]
    parts: Parts,
}

#[derive(Deserialize)]
struct Position {
    file: String,
    line: u64,
    column: u64,
    function: String,
}

/// The counters of a place, by the name of the operation and of the field.
#[derive(Deserialize)]
struct Parts {
    counts: Counters,
    /// What runs while a panic leaves functions. The program requests this memory too.
    counts_while_unwinding: Counters,
}

type Counters = BTreeMap<String, BTreeMap<String, u64>>;

impl Parts {
    fn requested_bytes(&self) -> u64 {
        let of_part = |counters: &Counters| {
            let bytes = |operation| {
                let fields = counters.get(operation);
                fields.and_then(|it| it.get("bytes")).copied().unwrap_or(0)
            };
            let blocks = bytes("allocate").saturating_sub(bytes("bookkeeping"));
            blocks.saturating_add(bytes("reallocate"))
        };
        of_part(&self.counts).saturating_add(of_part(&self.counts_while_unwinding))
    }
}

impl Allocations {
    /// Reads the counts in `report`, or says why there are none.
    pub(crate) fn read(report: &Path, limit: AllocationLimit) -> Result<Self, String> {
        let text = fs::read(report).map_err(|error| format!("there is no report: {error}"))?;
        let report: Report = serde_json::from_slice(&text)
            .map_err(|error| format!("the report is damaged: {error}"))?;
        let (Some(unattributed), Some(places)) = (report.unattributed, report.places) else {
            return Err(match report.incomplete_reasons.join(", ") {
                reason if reason == "interrupted" => {
                    "a signal or an error of the runtime ended its program".to_string()
                }
                reasons => reasons,
            });
        };
        let mut requested_bytes = unattributed.requested_bytes();
        let mut found = Vec::new();
        for ReportPlace { place, parts } in places {
            let bytes = parts.requested_bytes();
            requested_bytes = requested_bytes.saturating_add(bytes);
            if bytes > 0 {
                found.push(AllocationPlace {
                    file: place.file,
                    line: place.line,
                    column: place.column,
                    function: match place.function.as_str() {
                        PROGRAM_MAIN => "main".to_string(),
                        _ => place.function,
                    },
                    bytes,
                });
            }
        }
        // The report has the places in the order of the source, and the sort keeps it.
        found.sort_by_key(|place| std::cmp::Reverse(place.bytes));
        found.truncate(PLACES);
        Ok(Self {
            limit_bytes: limit.bytes,
            requested_bytes,
            complete: report.complete,
            places: found,
        })
    }

    pub(crate) fn is_exceeded(&self) -> bool {
        self.requested_bytes > self.limit_bytes
    }

    /// Why a test that did everything else right fails, if it does.
    pub(crate) fn problem(&self, limit: AllocationLimit, file: &str) -> Option<String> {
        if self.is_exceeded() {
            Some(self.exceeded(limit, file))
        } else if !self.complete {
            Some(not_counted(
                limit,
                file,
                "other threads still ran at its end",
            ))
        } else {
            None
        }
    }

    /// The error of a test that requested too much.
    pub(crate) fn exceeded(&self, limit: AllocationLimit, file: &str) -> String {
        let at_least = if self.complete { "" } else { "at least " };
        let message = format!(
            "the test requested {at_least}{} bytes of memory, and its limit is {}",
            self.requested_bytes, self.limit_bytes
        );
        let error = Diagnostic::error(EXCEEDED, message, file, limit.span);
        let mut text = diagnostics_pretty(&[error]);
        if !self.places.is_empty() {
            text.push_str("      = most of them come from:\n");
        }
        for place in &self.places {
            let AllocationPlace {
                file,
                line,
                column,
                function,
                bytes,
            } = place;
            text.push_str(&format!(
                "        {bytes} bytes: {file}:{line}:{column} in `{function}`\n"
            ));
        }
        text.trim_end().to_string()
    }
}

/// The error of a test whose requests nobody knows.
pub(crate) fn not_counted(limit: AllocationLimit, file: &str, reason: &str) -> String {
    let message = format!("nobody knows how much memory the test requested: {reason}");
    let help = "a test with a limit waits for its threads and tasks, and ends by itself, with \
                `exit` or with a panic";
    let error = Diagnostic::error(NOT_COUNTED, message, file, limit.span).with_help(help);
    diagnostics_pretty(&[error]).trim_end().to_string()
}
