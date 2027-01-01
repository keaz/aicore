//! The reports of other tools about the same change.
//!
//! Such a report can only make the verdict worse. It adds findings, or it says that something
//! has no answer. A report that says "passed" is listed, and it answers for nothing else.

use std::fs;

use serde::{Deserialize, Serialize};

use super::{Check, Found, Item, Options};

/// The version of the form of a report.
const EVIDENCE_VERSION: &str = "1.0";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceFile {
    schema_version: String,
    name: String,
    /// The checksums of the two versions, as `liyana review` shows them.
    base: String,
    candidate: String,
    status: EvidenceStatus,
    #[serde(default)]
    findings: Vec<EvidenceFinding>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceStatus {
    Passed,
    Findings,
    /// The tool has no answer.
    Unknown,
    /// The report is about other versions.
    Stale,
    /// The file is no report.
    Invalid,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceFinding {
    reason: String,
    message: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    line: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct EvidenceEntry {
    pub name: String,
    pub status: EvidenceStatus,
    pub findings: usize,
}

pub(super) fn check(
    options: &Options,
    [base, candidate]: &[String; 2],
    found: &mut Found,
) -> Vec<EvidenceEntry> {
    let mut entries: Vec<EvidenceEntry> = Vec::new();
    for path in &options.evidence {
        let shown = path.file_name().unwrap_or(path.as_os_str());
        let shown = shown.to_string_lossy().into_owned();
        let read = fs::read_to_string(path).map_err(|error| error.to_string());
        let file = read.and_then(|text| {
            let file: EvidenceFile =
                serde_json::from_str(&text).map_err(|error| error.to_string())?;
            match file.schema_version == EVIDENCE_VERSION {
                true => Ok(file),
                false => Err(format!(
                    "its form has the version `{}`",
                    file.schema_version
                )),
            }
        });
        let file = match file {
            Ok(file) => file,
            Err(error) => {
                let message = format!("`{shown}` is no report that `liyana` can read: {error}");
                found.unknown(Item::new(Check::Evidence, "invalid_evidence", message));
                entries.push(EvidenceEntry {
                    name: shown,
                    status: EvidenceStatus::Invalid,
                    findings: 0,
                });
                continue;
            }
        };
        let is_stale = file.base != *base || file.candidate != *candidate;
        let status = match file.status {
            _ if is_stale => EvidenceStatus::Stale,
            EvidenceStatus::Passed if !file.findings.is_empty() => EvidenceStatus::Findings,
            // Only `liyana` says these two.
            EvidenceStatus::Stale | EvidenceStatus::Invalid => EvidenceStatus::Unknown,
            status => status,
        };
        let name = &file.name;
        match status {
            EvidenceStatus::Stale => {
                let message = format!("the report `{name}` is about other versions of the files");
                found.unknown(Item::new(Check::Evidence, "stale_evidence", message));
            }
            EvidenceStatus::Unknown => {
                let message = format!("the report `{name}` has no answer");
                found.unknown(Item::new(Check::Evidence, "unknown_evidence", message));
            }
            EvidenceStatus::Findings if file.findings.is_empty() => {
                let message = format!("the report `{name}` has findings, and does not list them");
                found.review(Item::new(Check::Evidence, "evidence_finding", message));
            }
            _ => {}
        }
        // A finding is a finding, also when the tool did not see everything.
        for finding in file.findings.iter().filter(|_| !is_stale) {
            let message = format!("{name}: {} [{}]", finding.message, finding.reason);
            let item = Item::new(Check::Evidence, "evidence_finding", message)
                .at(&finding.file, finding.line);
            found.review(item);
        }
        entries.push(EvidenceEntry {
            name: name.clone(),
            status,
            findings: file.findings.len(),
        });
    }
    for name in &options.require_evidence {
        if !entries.iter().any(|it| it.name == *name) {
            let message = format!("the review needs the report `{name}`, and there is none");
            found.unknown(Item::new(Check::Evidence, "missing_evidence", message));
        }
    }
    entries
}
