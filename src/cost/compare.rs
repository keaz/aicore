//! Compares two saved ownership reports: `liyana diff --ownership`. It says for each
//! function what got worse, why, and where. It runs no program and compiles nothing.
//!
//! An answer that was absent and that nobody knows now is worse. A new function is not:
//! it has no answer to compare with.

mod changes;
mod pairs;
mod places;
mod read;
mod schema;
mod text;

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use serde::Serialize;

use super::report::one_line_from;
pub(super) use changes::cost_order;
use changes::{compare, Change, Kind};
use pairs::{without_types, Match, Pair, Pairs};
use places::Version;
use read::{Function, Saved, Side, Unusable};
pub use text::render;

/// The version of the form, with the rules of the ownership report.
pub const SCHEMA_VERSION: &str = "1.1";

/// The depth of a change: `{"functions": [{"changes": [{`.
const CHANGE_DEPTH: usize = 5;

/// The order is the one of the functions in the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Worse,
    /// The reports cannot say it.
    Review,
    Better,
    Added,
    Removed,
    /// Only the name changed.
    Equal,
}

impl Verdict {
    fn worse_if(is_worse: bool) -> Self {
        match is_worse {
            true => Self::Worse,
            false => Self::Better,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Comparison {
    pub schema_version: &'static str,
    pub phase: &'static str,
    /// Both reports have answers, and the answers can be compared.
    pub ok: bool,
    pub error: Option<Unusable>,
    /// `None` with an error, as the next two: then nothing looks like "no change".
    #[serde(flatten)]
    pub facts: Option<Facts>,
    pub summary: Option<Summary>,
    pub functions: Option<Vec<Entry>>,
}

/// What both reports have in common, and what each one says about itself.
#[derive(Debug, Clone, Serialize)]
pub struct Facts {
    pub model_version: String,
    pub target: String,
    pub profile: String,
    pub form: String,
    /// The text of `--function` of both reports.
    pub function: Option<String>,
    pub before: Input,
    pub after: Input,
    /// All files are equal. Then the compiler makes the difference.
    pub same_source: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Input {
    pub compiler_version: String,
    /// Whether the compiler knew all code of all functions.
    pub complete: bool,
}

/// How many functions have each verdict.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Summary {
    pub worse: usize,
    pub review: usize,
    pub better: usize,
    pub added: usize,
    pub removed: usize,
    /// Also those that are not in `functions`, because nothing changed.
    pub equal: usize,
    /// How many of all these have another name or module. They are in the other numbers.
    pub renamed: usize,
}

/// A function with a difference.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub key: String,
    /// The key in the report before, when it is another one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before_key: Option<String>,
    /// `None` for a function that only one report has.
    #[serde(rename = "match", skip_serializing_if = "Option::is_none")]
    pub by: Option<Match>,
    pub verdict: Verdict,
    pub file: String,
    pub line: usize,
    /// The function whose code changed: this one, or one that it calls.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub begins_in: Option<String>,
    /// The first one is the most important one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<Change>,
    /// The answers of a function that only one report has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answers: Option<Answers>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Answers {
    pub possible: BTreeSet<String>,
    pub unknown: BTreeSet<String>,
}

impl Comparison {
    pub fn of_files(before: &Path, after: &Path) -> Self {
        let result = Saved::read(before, Side::Before).and_then(|before| {
            let after = Saved::read(after, Side::After)?;
            before.check_comparable(&after)?;
            let (summary, functions) = compare_functions(&before, &after)?;
            Ok((Facts::new(&before, &after), summary, functions))
        });
        let mut comparison = Self {
            schema_version: SCHEMA_VERSION,
            phase: "ownership_diff",
            ok: result.is_ok(),
            error: None,
            facts: None,
            summary: None,
            functions: None,
        };
        match result {
            Ok((facts, summary, functions)) => {
                comparison.facts = Some(facts);
                comparison.summary = Some(summary);
                comparison.functions = Some(functions);
            }
            Err(error) => comparison.error = Some(error),
        }
        comparison
    }

    pub fn has_regression(&self) -> bool {
        self.summary.as_ref().is_some_and(|it| it.worse > 0)
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        one_line_from(CHANGE_DEPTH, self)
    }
}

impl Facts {
    fn new(before: &Saved, after: &Saved) -> Self {
        let input = |report: &Saved| Input {
            compiler_version: report.compiler_version.clone(),
            complete: report.complete,
        };
        Self {
            model_version: after.model_version.clone(),
            target: after.target.clone(),
            profile: after.profile.clone(),
            form: after.form.clone(),
            function: after.function.clone(),
            before: input(before),
            after: input(after),
            same_source: before.digests() == after.digests(),
        }
    }
}

fn compare_functions(before: &Saved, after: &Saved) -> Result<(Summary, Vec<Entry>), Unusable> {
    let mut pairs = Pairs::new(before, after);
    let is_empty = |report: &Saved| report.functions().next().is_none();
    let has_functions = !is_empty(before) && !is_empty(after);
    if !pairs.is_same_program() && (has_functions || before.packages() != after.packages()) {
        let message =
            "the two reports have no function in common, so they are about different programs";
        return Err(Unusable::new("scope_differs", message.to_string()));
    }
    let mut found = compare_pairs(&pairs);
    // Two functions without a common name are only of interest when one would be
    // worse than the other. Else they are one that is gone and one that is new.
    let is_other = |(pair, changes): &(Pair, Vec<Change>)| {
        pair.is_guess && verdict_of(changes) != Verdict::Worse
    };
    let others: Vec<&Function> = found
        .iter()
        .filter(|it| is_other(it))
        .map(|(pair, _)| pair.after)
        .collect();
    if !others.is_empty() {
        // Functions of two programs can have the same key.
        let is_kept = |pair: &Pair| !others.iter().any(|it| std::ptr::eq(*it, pair.after));
        let (kept, others): (Vec<_>, Vec<_>) = pairs.pairs.into_iter().partition(is_kept);
        pairs.pairs = kept;
        pairs.removed.extend(others.iter().map(|pair| pair.before));
        pairs.added.extend(others.iter().map(|pair| pair.after));
        found = compare_pairs(&pairs);
    }
    let changed: BTreeSet<&str> = found
        .iter()
        .filter(|(_, changes)| changes.iter().any(Change::is_own))
        .map(|(pair, _)| pair.after.key.as_str())
        .chain(pairs.added.iter().map(|it| it.key.as_str()))
        .collect();
    let takes_more: BTreeSet<&str> = found
        .iter()
        .filter(|(_, changes)| changes.iter().any(Change::is_taken_parameter))
        .map(|(pair, _)| pair.after.key.as_str())
        .collect();
    let mut summary = Summary::default();
    let mut functions = Vec::new();
    for (pair, changes) in found {
        let verdict = match verdict_of(&changes) {
            Verdict::Worse if pair.by == Match::MaybeRenamed => Verdict::Review,
            verdict => verdict,
        };
        let begins_in = begins_in(pair.after, &changes, &changed, &takes_more);
        let is_renamed = pair.by != Match::Key;
        summary.renamed += usize::from(is_renamed);
        summary.count(verdict);
        if changes.is_empty() && !is_renamed {
            continue;
        }
        let before_key = &pair.before.key;
        functions.push(Entry {
            before_key: (*before_key != pair.after.key).then(|| before_key.clone()),
            by: Some(pair.by),
            begins_in,
            changes,
            ..Entry::new(pair.after, verdict)
        });
    }
    let only_one = [
        (pairs.added, Verdict::Added),
        (pairs.removed, Verdict::Removed),
    ];
    for (list, verdict) in only_one {
        for function in list {
            summary.count(verdict);
            functions.push(Entry {
                answers: Some(Answers {
                    possible: function.possible.clone(),
                    unknown: function.unknown.clone(),
                }),
                ..Entry::new(function, verdict)
            });
        }
    }
    functions.sort_by_cached_key(|entry| {
        // The callers come after the function with the change.
        let is_caller = entry.begins_in.as_ref().is_some_and(|it| *it != entry.key);
        (entry.verdict, is_caller, entry.key.clone())
    });
    Ok((summary, functions))
}

fn compare_pairs<'r>(pairs: &Pairs<'r>) -> Vec<(Pair<'r>, Vec<Change>)> {
    // A guess can be wrong. So the callers see the code of both functions, and a function
    // that is worse makes its callers worse.
    let (guesses, sure): (Vec<&Pair>, Vec<&Pair>) = pairs.pairs.iter().partition(|it| it.is_guess);
    let with_key = |function: &'r Function| (function.key.as_str(), function);
    // Two programs can each have a `main`. A call does not say which one it means, so
    // it counts as a call of a function that both versions have.
    let known_before: BTreeSet<&str> = sure.iter().map(|it| it.before.key.as_str()).collect();
    let known_after: BTreeSet<&str> = sure.iter().map(|it| it.after.key.as_str()).collect();
    let removed = pairs.removed.iter().copied();
    let removed = removed.chain(guesses.iter().map(|pair| pair.before));
    let removed = removed.filter(|it| !known_before.contains(it.key.as_str()));
    let added = pairs.added.iter().copied();
    let added = added.chain(guesses.iter().map(|pair| pair.after));
    let added = added.filter(|it| !known_after.contains(it.key.as_str()));
    let keys = sure.iter();
    let keys = keys.map(|pair| (pair.before.key.as_str(), pair.after.key.as_str()));
    let before = Version {
        only_here: removed.map(with_key).collect(),
        keys: keys.collect(),
    };
    let after = Version {
        only_here: added.map(with_key).collect(),
        keys: HashMap::new(),
    };
    let name = |key: &'r str| without_types(key).rsplit("::").next().unwrap_or(key);
    let names = pairs.pairs.iter().filter(|pair| pair.by != Match::Key);
    let names: Vec<_> = names
        .map(|pair| (name(&pair.before.key), name(&pair.after.key)))
        .filter(|(old, new)| old != new)
        .collect();
    let compared = pairs.pairs.iter().map(|pair| {
        let changes = compare((pair.before, &before), (pair.after, &after), &names);
        (*pair, changes)
    });
    compared.collect()
}

fn verdict_of(changes: &[Change]) -> Verdict {
    let verdicts = changes.iter().map(|change| change.verdict);
    verdicts.min().unwrap_or(Verdict::Equal)
}

/// The function whose code explains the first change. `changed` are those with other
/// code, and `takes_more` those that take a parameter now. `None` when nothing changed,
/// or when the reports do not have the ways.
fn begins_in(
    function: &Function,
    changes: &[Change],
    changed: &BTreeSet<&str>,
    takes_more: &BTreeSet<&str>,
) -> Option<String> {
    let first = changes.first()?;
    let sites = &function.details.as_ref()?.sites;
    if first.kind == Kind::ShareAdded {
        // The caller keeps a value for itself that the called function takes now.
        let step = first
            .way
            .iter()
            .find_map(|way| way.steps.last()?.site.as_ref());
        let site = sites.iter().find(|site| Some(&site.key) == step);
        let mut calls = site.iter().flat_map(|site| &site.calls);
        if let Some(callee) = calls.find(|it| takes_more.contains(it.as_str())) {
            return Some(callee.clone());
        }
    }
    let steps = first.way.iter().flat_map(|way| &way.steps);
    let mut steps = steps.map(|step| step.function.as_str());
    let is_own = |change: &Change| change.is_own() && change.verdict == first.verdict;
    if changes.iter().any(is_own) {
        return Some(first.inside.as_ref().unwrap_or(&function.key).clone());
    }
    let last = steps.clone().last();
    let begins = steps.find(|name| *name != function.key && changed.contains(name));
    begins.or(last).map(str::to_string)
}

impl Entry {
    fn new(function: &Function, verdict: Verdict) -> Self {
        Self {
            key: function.key.clone(),
            before_key: None,
            by: None,
            verdict,
            file: function.file.clone(),
            line: function.line,
            begins_in: None,
            changes: Vec::new(),
            answers: None,
        }
    }
}

impl Summary {
    fn count(&mut self, verdict: Verdict) {
        *match verdict {
            Verdict::Worse => &mut self.worse,
            Verdict::Review => &mut self.review,
            Verdict::Better => &mut self.better,
            Verdict::Added => &mut self.added,
            Verdict::Removed => &mut self.removed,
            Verdict::Equal => &mut self.equal,
        } += 1;
    }
}
