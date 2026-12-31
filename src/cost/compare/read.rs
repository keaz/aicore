//! Reads a saved report of `liyana check --report-ownership --json`. It takes only the
//! fields that the comparison needs, so a report with more fields is fine.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::schema::{Problem, Schema};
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

/// The names of the fields in [`Details`].
const DETAILS: [&str; 4] = ["witnesses", "reasons", "sites", "shares"];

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

/// The report of the comparison that an error is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Before,
    After,
}

/// Why two reports cannot be compared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unusable {
    pub code: &'static str,
    pub message: String,
    /// `None` when each report is right, but they do not fit.
    #[serde(flatten)]
    pub input: Option<WrongInput>,
}

/// The report that is wrong, and the place in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WrongInput {
    pub report: Side,
    pub file: String,
    /// `programs[0].functions[2].sites`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// The key of the function with the field, or of the one that is there twice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

impl Unusable {
    pub fn new(code: &'static str, message: String) -> Self {
        Self {
            code,
            message,
            input: None,
        }
    }
}

const HOW: &str = "make it with `liyana check --report-ownership=full --json`";

impl Saved {
    /// The report in `path`, which has answers.
    pub fn read(path: &Path, side: Side) -> Result<Self, Unusable> {
        let file = path.display().to_string();
        let result = match fs::read_to_string(path) {
            Ok(text) => Self::parse(&file, &text),
            Err(error) => Err(Unusable::new(
                "unreadable",
                format!("cannot read {file}: {error}"),
            )),
        };
        result.map_err(|error| {
            let (field, key) = error.input.map_or((None, None), |it| (it.field, it.key));
            Unusable {
                input: Some(WrongInput {
                    report: side,
                    file,
                    field,
                    key,
                }),
                ..error
            }
        })
    }

    /// `file` is the name of the report for the messages.
    fn parse(file: &str, text: &str) -> Result<Self, Unusable> {
        let not_a_report = |why: String| {
            let message = format!("{file} is not an ownership report: {why}; {HOW}");
            Unusable::new("not_a_report", message)
        };
        let value: Value =
            serde_json::from_str(text).map_err(|error| not_a_report(error.to_string()))?;
        let wrong = |problem: Problem| {
            let Problem { field, what } = problem;
            let key = function_at(&value, &field).map(str::to_string);
            let place = match (field.as_str(), &key) {
                ("", _) => "the file".to_string(),
                (_, Some(key)) => format!("`{field}` of the function `{key}`"),
                _ => format!("`{field}`"),
            };
            Unusable {
                input: Some(WrongInput {
                    report: Side::Before,
                    file: file.to_string(),
                    field: (!field.is_empty()).then_some(field),
                    key,
                }),
                ..not_a_report(format!("{place} {what}"))
            }
        };
        let phase = value["phase"].as_str();
        let version = value["schema_version"].as_str().filter(|version| {
            phase == Some("ownership") && first_number(version) != first_number(SCHEMA_VERSION)
        });
        if let Some(version) = version {
            return Err(Unusable::new(
                "version_not_supported",
                format!(
                    "{file} has the form {version:?}, and this compiler reads {}.x; {HOW}",
                    first_number(SCHEMA_VERSION)
                ),
            ));
        }
        let has_new_words =
            second_number(&value["schema_version"]) > second_number(&SCHEMA_VERSION.into());
        Schema::of_reports(has_new_words)
            .check(&value)
            .map_err(wrong)?;
        let report: Self =
            Self::deserialize(&value).map_err(|error| not_a_report(error.to_string()))?;
        if !report.ok {
            return Err(Unusable::new(
                "failed_check",
                format!("{file} has no answers, because its check failed; `diagnostics` and `error` in it say why"),
            ));
        }
        report.check_repeated(file)?;
        report.check_parts(&value).map_err(wrong)?;
        Ok(report)
    }

    /// The comparison finds a function by its key, so it would not see a second one.
    fn check_repeated(&self, file: &str) -> Result<(), Unusable> {
        let mut functions = HashMap::new();
        for (index, program) in self.programs.iter().flatten().enumerate() {
            let mut in_program = HashMap::new();
            for (number, function) in program.functions.iter().enumerate() {
                let field = format!("programs[{index}].functions[{number}]");
                let Function { key, file: at, .. } = function;
                let same = functions.insert((&program.package, at, key), field.clone());
                let Some(first) = in_program.insert(key, field.clone()).or(same) else {
                    continue;
                };
                let message = format!(
                    "{file} has the function `{key}` twice, in `{first}` and in `{field}`; {HOW}"
                );
                return Err(Unusable {
                    input: Some(WrongInput {
                        report: Side::Before,
                        file: file.to_string(),
                        field: Some(field),
                        key: Some(key.clone()),
                    }),
                    ..Unusable::new("duplicate_function", message)
                });
            }
        }
        Ok(())
    }

    /// The parts of a report belong together. The schema cannot say these rules.
    fn check_parts(&self, value: &Value) -> Result<(), Problem> {
        let problem = |field: String, what: &str| {
            Err(Problem {
                field,
                what: what.to_string(),
            })
        };
        let Some(programs) = &self.programs else {
            return problem("programs".to_string(), "is null, and `ok` is true");
        };
        if !value["error"].is_null() {
            return problem("error".to_string(), "is not null, and `ok` is true");
        }
        let mut functions = programs.iter().flat_map(|it| &it.functions);
        if self.complete != functions.all(|it| it.unknown.is_empty()) {
            let what = "does not fit `unknown` of the functions";
            return problem("complete".to_string(), what);
        }
        for (index, program) in programs.iter().enumerate() {
            for (number, function) in program.functions.iter().enumerate() {
                let field = |part: &str| format!("programs[{index}].functions[{number}].{part}");
                let parts = &value["programs"][index]["functions"][number];
                let mut names = DETAILS.iter().filter(|_| self.form == "full");
                if let Some(name) = names.find(|name| parts.get(**name).is_none()) {
                    return problem(field(name), "is missing, and `form` is `full`");
                }
                if let Some((part, what)) = function.wrong_part() {
                    return problem(field(&part), &what);
                }
            }
        }
        Ok(())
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
    /// The field that does not fit the others. The full form has a way to each operation,
    /// the reasons for what nobody knows, and what the called functions can do.
    fn wrong_part(&self) -> Option<(String, String)> {
        let wrong = |field: &str, what: String| Some((field.to_string(), what));
        let details = self.details.as_ref()?;
        let mut ways = self.possible.iter();
        if let Some(name) = ways.find(|it| !details.witnesses.contains_key(*it)) {
            return wrong("witnesses", format!("has no way to `{name}`"));
        }
        let mut ways = details.witnesses.keys();
        if let Some(name) = ways.find(|it| !self.possible.contains(*it)) {
            return wrong("possible", format!("does not have `{name}` of `witnesses`"));
        }
        let reasons = details.reasons.iter().map(|it| &it.reason);
        if reasons.collect::<BTreeSet<_>>() != self.unknown.iter().collect() {
            return wrong(
                "reasons",
                "does not have the reasons in `unknown`".to_string(),
            );
        }
        if details.shares.len() != self.share_count {
            return wrong(
                "shares",
                format!("does not have {} items", self.share_count),
            );
        }
        let mut keys = BTreeSet::new();
        for (number, site) in details.sites.iter().enumerate() {
            let field = |name: &str| format!("sites[{number}]{name}");
            if !keys.insert(&site.key) {
                return wrong(&field(".key"), format!("is `{}` twice", site.key));
            }
            if site.kind == "call" && site.reaches.is_none() {
                return wrong(&field(".reaches"), "is missing".to_string());
            }
        }
        None
    }
}

/// The key of the function that the path `field` goes through.
fn function_at<'v>(report: &'v Value, field: &str) -> Option<&'v str> {
    let mut steps = field.split(['[', ']']);
    let mut index = |name: &str| {
        (steps.next()? == name).then_some(())?;
        steps.next()?.parse::<usize>().ok()
    };
    let (program, function) = (index("programs")?, index(".functions")?);
    report["programs"][program]["functions"][function]["key"].as_str()
}

fn first_number(version: &str) -> &str {
    version.split('.').next().unwrap_or_default()
}

fn second_number(version: &Value) -> u64 {
    let number = version.as_str().and_then(|it| it.split('.').nth(1));
    number.and_then(|it| it.parse().ok()).unwrap_or(0)
}
