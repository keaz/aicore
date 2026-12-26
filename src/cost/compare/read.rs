//! Reads a saved report of `aic check --report-ownership --json`. It takes only the
//! fields that the comparison needs, so a report with more fields is fine.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{from_value, Value};

use crate::cost::report::SCHEMA_VERSION;
use crate::ownership::ParameterMode;

#[derive(Debug, Clone, Deserialize)]
pub struct Saved {
    pub ok: bool,
    pub complete: bool,
    pub compiler_version: String,
    pub model_version: String,
    pub target: String,
    pub profile: String,
    pub form: String,
    pub function: Option<String>,
    pub programs: Option<Vec<Program>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Program {
    pub package: String,
    pub input: String,
    pub digest: String,
    pub functions: Vec<Function>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Function {
    pub key: String,
    pub file: String,
    pub line: usize,
    #[serde(default)]
    pub parameters: Vec<ParameterMode>,
    pub possible: BTreeSet<String>,
    pub unknown: BTreeSet<String>,
    pub share_count: usize,
    /// `None` in the short form.
    #[serde(flatten)]
    pub details: Option<Details>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Details {
    pub witnesses: BTreeMap<String, Way>,
    pub reasons: Vec<Reason>,
    pub sites: Vec<Site>,
    pub shares: Vec<Share>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reason {
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub witness: Option<Way>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Way {
    pub steps: Vec<Step>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub left_out: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub function: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<Position>,
    pub in_loop: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub file: String,
    #[serde(flatten)]
    pub point: Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Site {
    pub key: String,
    kind: String,
    pub span: Option<Point>,
    pub in_loop: bool,
    /// `always` or `sometimes` for each operation of the place itself.
    pub operations: BTreeMap<String, String>,
    #[serde(default)]
    pub calls: BTreeSet<String>,
    /// What the functions in `calls` can do.
    pub reaches: Option<BTreeSet<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Share {
    pub value: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub kept_by: KeptBy,
    pub reason: String,
    pub in_loop: bool,
    pub at: Point,
    pub later_use: Option<Point>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    pub hints: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptBy {
    pub kind: String,
    pub name: Option<String>,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// Why two reports cannot be compared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unusable {
    pub code: &'static str,
    pub message: String,
}

impl Unusable {
    pub fn new(code: &'static str, message: String) -> Self {
        Self { code, message }
    }
}

impl Saved {
    /// The report in `path`, which has answers.
    pub fn read(path: &Path) -> Result<Self, Unusable> {
        let name = path.display();
        let text = fs::read_to_string(path)
            .map_err(|error| Unusable::new("unreadable", format!("cannot read {name}: {error}")))?;
        let not_a_report = |why: String| {
            let how = "make it with `aic check --report-ownership=full --json`";
            Unusable::new(
                "not_a_report",
                format!("{name} is not an ownership report: {why}; {how}"),
            )
        };
        let value: Value =
            serde_json::from_str(&text).map_err(|error| not_a_report(error.to_string()))?;
        if value["phase"] != "ownership" {
            return Err(not_a_report("`phase` is not `ownership`".to_string()));
        }
        let version = value["schema_version"].as_str().unwrap_or_default();
        if first_number(version) != first_number(SCHEMA_VERSION) {
            return Err(Unusable::new(
                "version_not_supported",
                format!(
                    "{name} has the form {version:?}, and this compiler reads {}.x",
                    first_number(SCHEMA_VERSION)
                ),
            ));
        }
        let report: Self = from_value(value).map_err(|error| not_a_report(error.to_string()))?;
        let functions = report
            .programs
            .iter()
            .flatten()
            .flat_map(|it| &it.functions);
        if !report.ok || report.programs.is_none() {
            return Err(Unusable::new(
                "failed_check",
                format!("{name} has no answers, because its check failed; `diagnostics` and `error` in it say why"),
            ));
        }
        for function in functions {
            if report.form == "full" && !function.is_whole() {
                let key = &function.key;
                return Err(not_a_report(format!("`{key}` does not have all its parts")));
            }
        }
        Ok(report)
    }

    /// Two reports say the same with the same words only when these are equal.
    pub fn check_comparable(&self, after: &Self) -> Result<(), Unusable> {
        let fields = [
            (
                "model_differs",
                "model_version",
                &self.model_version,
                &after.model_version,
            ),
            ("target_differs", "target", &self.target, &after.target),
            ("profile_differs", "profile", &self.profile, &after.profile),
            ("form_differs", "form", &self.form, &after.form),
        ];
        let differs = fields.into_iter().find(|(_, _, old, new)| old != new);
        if let Some((code, field, old, new)) = differs {
            let message = format!(
                "`{field}` is `{old}` before and `{new}` after; make both reports in the same way"
            );
            return Err(Unusable::new(code, message));
        }
        if self.function != after.function {
            let name = |report: &Self| match &report.function {
                Some(name) => format!("`{name}`"),
                None => "all functions".to_string(),
            };
            let (old, new) = (name(self), name(after));
            let message =
                format!("the report before is about {old}, and the one after about {new}");
            return Err(Unusable::new("function_differs", message));
        }
        Ok(())
    }

    pub fn functions(&self) -> impl Iterator<Item = (&str, &Function)> + '_ {
        let programs = self.programs.iter().flatten();
        programs.flat_map(|program| {
            let functions = program.functions.iter();
            functions.map(|function| (program.input.as_str(), function))
        })
    }

    pub fn packages(&self) -> BTreeSet<&str> {
        let programs = self.programs.iter().flatten();
        programs.map(|program| program.package.as_str()).collect()
    }

    pub fn digests(&self) -> Vec<&str> {
        let programs = self.programs.iter().flatten();
        programs.map(|program| program.digest.as_str()).collect()
    }
}

impl Function {
    /// The report in the full form has a way to each operation, and knows what the
    /// called functions can do.
    fn is_whole(&self) -> bool {
        self.details.as_ref().is_some_and(|details| {
            let mut sites = details.sites.iter();
            self.possible
                .iter()
                .all(|it| details.witnesses.contains_key(it))
                && sites.all(|site| site.kind != "call" || site.reaches.is_some())
                && details.shares.len() == self.share_count
        })
    }
}

fn first_number(version: &str) -> &str {
    version.split('.').next().unwrap_or_default()
}
