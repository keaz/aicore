//! What is different in one function: the answers for a call, and the code itself.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::places::{differences, Place, Shared, Version};
use super::read::{Function, Position, Reason, Share, Step, Way};
use super::Verdict;
use crate::cost::contracts::is_judged;
use crate::ownership::{pair_shares, ParameterMode, ShareFacts};

/// One difference. The kinds are in the order of importance: a change of the code comes
/// before the answer that it explains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    ShareAdded,
    ParameterModeChanged,
    OperationAdded,
    AnswerLost,
    PlaceAdded,
    PlaceChanged,
    ShareCountChanged,
    ReasonAdded,
    ShareRemoved,
    ShareLeftLoop,
    OperationRemoved,
    AnswerGained,
    PlaceRemoved,
}

#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub kind: Kind,
    pub verdict: Verdict,
    /// The function with the place, when it is another one: only one version has it, and
    /// this function calls it.
    #[serde(rename = "in", skip_serializing_if = "Option::is_none")]
    pub inside: Option<String>,
    /// What changed: the operations that are new, gone or not known any more.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub operations: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old: Option<Fact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new: Option<Fact>,
    /// Why nobody knows the answer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<Reason>,
    /// The calls to the place, in the version that has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub way: Option<Way>,
    #[serde(skip)]
    in_loop: bool,
}

/// What a report says.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Fact {
    Answer(Answer),
    Count(usize),
    Parameter(ParameterMode),
    Share(Share),
    Place(PlaceFacts),
}

/// Whether a call does an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Absent,
    Possible,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PlaceFacts {
    pub key: String,
    pub in_loop: bool,
    pub operations: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calls: Option<BTreeSet<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reaches: Option<BTreeSet<String>>,
}

/// From the one that costs most. A tool shows the first one.
const BY_COST: [&str; 7] = [
    "detach",
    "copy",
    "allocate",
    "reallocate",
    "cross_thread",
    "retain",
    "release",
];

pub fn cost_order(operation: &str) -> usize {
    let known = BY_COST.iter().position(|it| *it == operation);
    known.unwrap_or(BY_COST.len())
}

fn by_cost<'o>(operations: impl IntoIterator<Item = &'o str>) -> Vec<String> {
    let mut names: Vec<&str> = operations.into_iter().collect();
    names.sort_by_key(|name| (cost_order(name), *name));
    names.into_iter().map(str::to_string).collect()
}

impl Change {
    fn new(kind: Kind, verdict: Verdict) -> Self {
        Self {
            kind,
            verdict,
            inside: None,
            operations: Vec::new(),
            old: None,
            new: None,
            reasons: Vec::new(),
            way: None,
            in_loop: false,
        }
    }

    /// Whether the code of the function changed, and not only that of a called one.
    pub fn is_own(&self) -> bool {
        use Kind::*;
        !matches!(
            self.kind,
            OperationAdded | OperationRemoved | AnswerLost | AnswerGained | ReasonAdded
        )
    }

    pub fn is_taken_parameter(&self) -> bool {
        (self.kind, self.verdict) == (Kind::ParameterModeChanged, Verdict::Worse)
    }

    fn by_importance(&self, other: &Self) -> Ordering {
        let order = |it: &Self| {
            let operation = it.operations.first().map_or(0, |it| cost_order(it));
            (it.verdict, !it.in_loop, it.kind, operation)
        };
        order(self).cmp(&order(other))
    }
}

/// The differences between two versions of a function, the most important one first.
pub fn compare(
    (old, before): (&Function, &Version),
    (new, after): (&Function, &Version),
    names: &[(&str, &str)],
) -> Vec<Change> {
    let mut changes = parameter_changes(old, new);
    changes.extend(answer_changes(old, new));
    if new.details.is_some() {
        let (old, code) = (before.code_of(old), after.code_of(new));
        changes.extend(share_changes(new, &old.shares, &code.shares, names));
        changes.extend(place_changes(new, old.places, code.places));
    } else if old.share_count != new.share_count {
        let is_more = new.share_count > old.share_count;
        changes.push(Change {
            old: Some(Fact::Count(old.share_count)),
            new: Some(Fact::Count(new.share_count)),
            ..Change::new(Kind::ShareCountChanged, Verdict::worse_if(is_more))
        });
    }
    changes.sort_by(Change::by_importance);
    changes
}

/// The parameters with the same name in both versions, or the only one with another name.
fn parameter_changes(old: &Function, new: &Function) -> Vec<Change> {
    let mut before: Vec<_> = old.parameters.iter().collect();
    let mut after: Vec<_> = new.parameters.iter().collect();
    let mut pairs = Vec::new();
    after.retain(|new| {
        let known = before.iter().position(|old| old.name == new.name);
        pairs.extend(known.map(|at| (before.remove(at), *new)));
        known.is_none()
    });
    if let ([old], [new]) = (before.as_slice(), after.as_slice()) {
        pairs.push((old, new));
    }
    // One of another kind has another type, so the callers changed too.
    pairs.retain(|(old, new)| old.value == new.value);
    let changes = pairs.into_iter().filter_map(|(old, new)| {
        let is_worse = new.costs_more_than(old);
        (is_worse || old.costs_more_than(new)).then(|| Change {
            old: Some(Fact::Parameter(old.clone())),
            new: Some(Fact::Parameter(new.clone())),
            ..Change::new(Kind::ParameterModeChanged, Verdict::worse_if(is_worse))
        })
    });
    changes.collect()
}

/// The answers for a call, with everything that it runs.
fn answer_changes(old: &Function, new: &Function) -> Vec<Change> {
    use Answer::*;
    let answer = |function: &Function, operation| match function.possible.contains(operation) {
        true => Possible,
        false if function.unknown.is_empty() => Absent,
        false => Unknown,
    };
    let mut changes: Vec<Change> = Vec::new();
    let mut lost = Vec::new();
    let mut gained = Vec::new();
    for operation in BY_COST {
        let answers = (answer(old, operation), answer(new, operation));
        let (kind, verdict, of) = match answers {
            (Absent, Unknown) => {
                lost.push(operation);
                continue;
            }
            (Unknown, Absent) => {
                gained.push(operation);
                continue;
            }
            (Absent | Unknown, Possible) => (Kind::OperationAdded, Verdict::Worse, new),
            (Possible, Absent) => (Kind::OperationRemoved, Verdict::Better, old),
            (Possible, Unknown) => (Kind::OperationRemoved, Verdict::Review, old),
            (Absent, Absent) | (Possible, Possible) | (Unknown, Unknown) => continue,
        };
        let details = of.details.as_ref();
        let way = details.and_then(|it| it.witnesses.get(operation));
        // The operations at one place are one change.
        let known = changes.iter_mut().find(|it| {
            (it.kind, &it.old, it.way.as_ref()) == (kind, &Some(Fact::Answer(answers.0)), way)
        });
        if let Some(known) = known {
            known.operations.push(operation.to_string());
            continue;
        }
        let mut steps = way.iter().flat_map(|way| &way.steps);
        changes.push(Change {
            operations: vec![operation.to_string()],
            old: Some(Fact::Answer(answers.0)),
            new: Some(Fact::Answer(answers.1)),
            in_loop: steps.any(|step| step.in_loop),
            way: way.cloned(),
            ..Change::new(kind, verdict)
        });
    }
    // The answers can stay when a second reason is there.
    let is_new = |reason: &&str| !old.unknown.contains(*reason);
    let names: BTreeSet<&str> = new
        .unknown
        .iter()
        .map(String::as_str)
        .filter(is_new)
        .collect();
    let (kind, verdict) = match lost.is_empty() {
        true => (Kind::ReasonAdded, Verdict::Review),
        false => (Kind::AnswerLost, Verdict::Worse),
    };
    if !names.is_empty() {
        let reasons = reasons_of(new, &names);
        changes.push(Change {
            old: (!lost.is_empty()).then_some(Fact::Answer(Absent)),
            new: (!lost.is_empty()).then_some(Fact::Answer(Unknown)),
            operations: by_cost(lost),
            way: reasons.iter().find_map(|reason| reason.witness.clone()),
            reasons,
            ..Change::new(kind, verdict)
        });
    }
    if !gained.is_empty() {
        changes.push(Change {
            operations: by_cost(gained),
            old: Some(Fact::Answer(Unknown)),
            new: Some(Fact::Answer(Absent)),
            ..Change::new(Kind::AnswerGained, Verdict::Better)
        });
    }
    changes
}

/// The reasons with one of the `names`. The short form has only the names.
fn reasons_of(function: &Function, names: &BTreeSet<&str>) -> Vec<Reason> {
    match &function.details {
        Some(details) => {
            let reasons = details.reasons.iter();
            let reasons = reasons.filter(|it| names.contains(it.reason.as_str()));
            reasons.cloned().collect()
        }
        None => {
            let reasons = names.iter().map(|name| Reason {
                reason: name.to_string(),
                name: None,
                witness: None,
            });
            reasons.collect()
        }
    }
}

fn share_changes(
    function: &Function,
    old: &[Shared],
    new: &[Shared],
    names: &[(&str, &str)],
) -> Vec<Change> {
    let mut before: Vec<ShareFacts> = old.iter().map(Shared::facts).collect();
    for share in &mut before {
        // The function that keeps the value can have another name now.
        let name = names.iter().find(|(old, _)| share.keeper_name == Some(old));
        if let Some((_, new)) = name {
            share.keeper_name = Some(new);
        }
    }
    let after: Vec<ShareFacts> = new.iter().map(Shared::facts).collect();
    let pairs = pair_shares(&before, &after);
    let left_loop = pairs
        .pairs
        .iter()
        .filter(|(old, new)| before[*old].in_loop && !after[*new].in_loop);
    let mut changes = Vec::new();
    let mut add = |kind, old: Option<&Shared>, new: Option<&Shared>| {
        let Some(shared) = new.or(old) else { return };
        let verdict = Verdict::worse_if(kind == Kind::ShareAdded);
        let fact = |shared: Option<&Shared>| {
            shared.map(|it| {
                Fact::Share(Share {
                    in_loop: it.in_loop,
                    ..it.share.clone()
                })
            })
        };
        let of = &shared.function.key;
        changes.push(Change {
            inside: (*of != function.key).then(|| of.clone()),
            old: fact(old),
            new: fact(new),
            way: Some(way_to_share(shared)),
            in_loop: shared.in_loop,
            ..Change::new(kind, verdict)
        });
    };
    // The other pairs that fit are shares that a loop makes now and did not before.
    let gone: Vec<ShareFacts> = pairs.gone.iter().map(|at| before[*at]).collect();
    let outside = |at: &usize| ShareFacts {
        in_loop: false,
        ..after[*at]
    };
    let added: Vec<ShareFacts> = pairs.new.iter().map(outside).collect();
    let entered = pair_shares(&gone, &added);
    for (before, after) in &entered.pairs {
        let shares = (&old[pairs.gone[*before]], &new[pairs.new[*after]]);
        add(Kind::ShareAdded, Some(shares.0), Some(shares.1));
    }
    for at in entered.new {
        add(Kind::ShareAdded, None, Some(&new[pairs.new[at]]));
    }
    for at in entered.gone {
        add(Kind::ShareRemoved, Some(&old[pairs.gone[at]]), None);
    }
    for (before, after) in left_loop {
        add(Kind::ShareLeftLoop, Some(&old[*before]), Some(&new[*after]));
    }
    changes
}

fn way_to_share(shared: &Shared) -> Way {
    let step = Step {
        function: shared.function.key.clone(),
        site: shared.share.site.clone(),
        at: Some(Position {
            file: shared.function.file.clone(),
            point: shared.share.at,
        }),
        in_loop: shared.share.in_loop,
    };
    Way {
        steps: vec![step],
        left_out: 0,
    }
}

fn place_changes(function: &Function, old: Vec<Place>, new: Vec<Place>) -> Vec<Change> {
    let differences = differences(old, new);
    let mut changes = Vec::new();
    let mut add = |kind, is_worse, operations: BTreeSet<&str>, places: [Option<&Place>; 2]| {
        let [old, new] = places;
        let Some(place) = new.or(old) else { return };
        let of = &place.function.key;
        changes.push(Change {
            inside: (*of != function.key).then(|| of.clone()),
            operations: by_cost(operations),
            old: old.map(place_fact),
            new: new.map(place_fact),
            way: Some(place.way()),
            in_loop: place.in_loop,
            ..Change::new(kind, Verdict::worse_if(is_worse))
        });
    };
    for place in &differences.new {
        let operations = place.all.clone();
        add(Kind::PlaceAdded, true, operations, [None, Some(place)]);
    }
    for place in &differences.gone {
        let operations = place.all.clone();
        add(Kind::PlaceRemoved, false, operations, [Some(place), None]);
    }
    for (old, new) in &differences.changed {
        let (more, less) = (more_work(old, new), more_work(new, old));
        let is_worse = !more.is_empty();
        let operations = if is_worse { more } else { less };
        if !operations.is_empty() {
            let places = [Some(old), Some(new)];
            add(Kind::PlaceChanged, is_worse, operations, places);
        }
    }
    changes
}

/// The operations that `new` does and `old` does not, or that it does more often.
fn more_work<'r>(old: &Place<'r>, new: &Place<'r>) -> BTreeSet<&'r str> {
    if new.in_loop && !old.in_loop {
        return new.all.clone();
    }
    // The answers for a called function are in the entry of that function.
    let is_known = |operation: &str| match old.calls == new.calls {
        true => old.own.contains_key(operation) || !new.own.contains_key(operation),
        false => old.all.contains(operation),
    };
    let is_always = |place: &Place, operation: &str| place.own.get(operation) == Some(&"always");
    let is_more_often = |operation: &str| {
        old.own.contains_key(operation) && is_always(new, operation) && !is_always(old, operation)
    };
    let operations = new.all.iter().copied();
    operations
        .filter(|it| !is_known(it) || is_more_often(it))
        .collect()
}

fn place_fact(place: &Place) -> Fact {
    let owned = |name: &&str| name.to_string();
    let reached = place.site.reaches.iter().flatten();
    let reached = reached.filter(|it| is_judged(it)).cloned();
    let has_calls = !place.calls.is_empty();
    let own = place.own.iter();
    Fact::Place(PlaceFacts {
        key: place.site.key.clone(),
        in_loop: place.in_loop,
        operations: own.map(|(name, when)| (owned(name), owned(when))).collect(),
        calls: has_calls.then(|| place.calls.iter().map(owned).collect()),
        reaches: has_calls.then(|| reached.collect()),
    })
}
