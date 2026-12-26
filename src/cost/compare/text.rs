//! The comparison as text: the functions that got worse first, each with the reason.

use std::collections::BTreeSet;
use std::fmt::Write;

use super::changes::{Answer, Change, Fact, Kind};
use super::read::{Share, Way};
use super::{Comparison, Entry, Match, Verdict};
use crate::ownership::{keeper_words, owner_words, ParameterMode};

pub fn render(comparison: &Comparison) -> String {
    let mut text = String::new();
    let Some(summary) = &comparison.summary else {
        return text;
    };
    let functions = comparison.functions.as_deref().unwrap_or_default();
    for entry in functions {
        render_entry(entry, &mut text);
    }
    let counts = [
        (summary.worse, "worse"),
        (summary.review, "to review"),
        (summary.better, "better"),
        (summary.added, "added"),
        (summary.removed, "removed"),
        (summary.equal, "equal"),
    ];
    let counts = counts.into_iter().filter(|(count, _)| *count > 0);
    let counts: Vec<String> = counts
        .map(|(count, what)| format!("{count} {what}"))
        .collect();
    let counts = match counts.is_empty() {
        true => "no functions".to_string(),
        false => counts.join(", "),
    };
    let _ = writeln!(text, "ownership: {counts}");
    let is_same_source = comparison.facts.as_ref().is_some_and(|it| it.same_source);
    if is_same_source && !functions.is_empty() {
        text.push_str("The source is the same, so the compiler makes the difference.\n");
    }
    text
}

fn render_entry(entry: &Entry, text: &mut String) {
    let Entry {
        key, file, line, ..
    } = entry;
    let verdict = match entry.verdict {
        Verdict::Worse => "worse",
        Verdict::Review => "to review",
        Verdict::Better => "better",
        Verdict::Added => "added",
        Verdict::Removed => "removed",
        Verdict::Equal => "equal",
    };
    let _ = write!(text, "{file}:{line}: {key}: {verdict}");
    if let Some(before) = &entry.before_key {
        let how = match entry.by {
            Some(Match::MaybeRenamed) => "it can be",
            _ => "it was",
        };
        let _ = write!(text, ", {how} {before}");
    }
    if let Some(answers) = &entry.answers {
        let names = |names: &BTreeSet<String>| {
            names
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (possible, unknown) = (names(&answers.possible), names(&answers.unknown));
        let _ = match (possible.as_str(), unknown.as_str()) {
            ("", "") => write!(text, ": none"),
            (possible, "") => write!(text, ": {possible}"),
            ("", unknown) => write!(text, ": unknown ({unknown})"),
            _ => write!(text, ": {possible}, and unknown ({unknown})"),
        };
    }
    text.push('\n');
    let other = entry.begins_in.as_ref().filter(|it| *it != key);
    if let Some(other) = other {
        let _ = writeln!(text, "  because of {other}");
    }
    for (at, change) in entry.changes.iter().enumerate() {
        // The other answers are in the entry of the function that explains the first one.
        let is_there = other.is_some() && at > 0 && !change.is_own();
        if !is_there && !is_told_by_other(change, &entry.changes) {
            let _ = writeln!(text, "  {}", change_text(change));
        }
    }
}

/// An answer is different because of a place, and a retain is there because of a second
/// owner. The line of the place or of the second owner is enough.
fn is_told_by_other(change: &Change, all: &[Change]) -> bool {
    let place = |change: &Change| {
        let step = change.way.as_ref()?.steps.first()?;
        Some((step.function.clone(), step.site.clone()?))
    };
    let Some(wanted) = place(change) else {
        return false;
    };
    let is_answer = matches!(change.kind, Kind::OperationAdded | Kind::OperationRemoved);
    let is_retain = change.kind == Kind::PlaceChanged && change.operations == ["retain"];
    all.iter().any(|other| {
        let tells = match other.kind {
            Kind::ShareAdded => is_retain,
            Kind::PlaceAdded | Kind::PlaceChanged | Kind::PlaceRemoved => is_answer,
            _ => false,
        };
        tells && other.verdict == change.verdict && place(other).as_ref() == Some(&wanted)
    })
}

fn change_text(change: &Change) -> String {
    let operations = change.operations.join(", ");
    let way = change.way.as_ref().map_or(String::new(), way_text);
    let reasons = reasons_text(change);
    let in_loop = match change.new.as_ref().or(change.old.as_ref()) {
        Some(Fact::Place(place)) if place.in_loop => ", in a loop",
        Some(Fact::Share(share)) if share.in_loop => ", on every turn of a loop",
        _ => "",
    };
    match (change.kind, &change.old, &change.new) {
        (Kind::ShareAdded, Some(_), Some(Fact::Share(share))) => {
            let share = share_text(share);
            format!("a second owner{in_loop} now, and not in the loop before: {share}: {way}")
        }
        (Kind::ShareAdded, None, Some(Fact::Share(share))) => {
            format!("new second owner: {}{in_loop}: {way}", share_text(share))
        }
        (Kind::ShareRemoved, Some(Fact::Share(share)), _) => {
            format!("no second owner any more: {} had one{in_loop}", share.value)
        }
        (Kind::ShareLeftLoop, _, Some(Fact::Share(share))) => {
            format!(
                "{} gets its second owner outside of the loop now: {way}",
                share.value
            )
        }
        (Kind::ParameterModeChanged, Some(Fact::Parameter(old)), Some(Fact::Parameter(new))) => {
            parameter_text(old, new)
        }
        (Kind::OperationRemoved, _, Some(Fact::Answer(Answer::Unknown))) => {
            format!("not known any more: {operations}")
        }
        (Kind::ShareCountChanged, Some(Fact::Count(old)), Some(Fact::Count(new))) => {
            let places = if *new == 1 { "place" } else { "places" };
            format!("{new} {places} with a second owner, and {old} before")
        }
        (Kind::OperationAdded, ..) if way.is_empty() => format!("new: {operations}"),
        (Kind::OperationAdded, ..) => format!("new: {operations}: {way}"),
        (Kind::OperationRemoved, ..) => format!("gone: {operations}"),
        (Kind::AnswerLost, ..) => {
            format!("nobody knows any more whether it does {operations}: {reasons}")
        }
        (Kind::AnswerGained, ..) => format!("never now, and not known before: {operations}"),
        (Kind::ReasonAdded, ..) => format!("more code that the compiler does not know: {reasons}"),
        (Kind::PlaceRemoved, ..) => format!("gone: {operations}{in_loop}, which was at {way}"),
        (Kind::PlaceChanged, ..) if change.verdict == Verdict::Better => {
            format!("less: {operations}{in_loop}: {way}")
        }
        (Kind::PlaceAdded | Kind::PlaceChanged, ..) => {
            format!("more: {operations}{in_loop}: {way}")
        }
        // The facts always fit to the kind.
        (Kind::ShareAdded | Kind::ShareRemoved | Kind::ShareLeftLoop, ..)
        | (Kind::ParameterModeChanged | Kind::ShareCountChanged, ..) => String::new(),
    }
}

fn parameter_text(old: &ParameterMode, new: &ParameterMode) -> String {
    let (before, now) = (old.describe(), new.describe());
    let before = before.split(':').next().unwrap_or_default();
    let (now, effect) = now.split_once(": ").unwrap_or((&now, ""));
    let name = &new.name;
    format!("parameter '{name}': {now} now, and {before} before; {effect}")
}

fn reasons_text(change: &Change) -> String {
    let reasons = change.reasons.iter().map(|reason| {
        let name = reason
            .name
            .as_ref()
            .map_or(String::new(), |it| format!(" {it}"));
        let way = reason.witness.as_ref().map_or(String::new(), way_text);
        let at = if way.is_empty() { "" } else { " at " };
        format!("{}{name}{at}{way}", reason.reason)
    });
    reasons.collect::<Vec<_>>().join(", ")
}

fn share_text(share: &Share) -> String {
    let keeper = keeper_words(&share.kept_by.kind, share.kept_by.name.as_deref());
    let owner = match &share.later_use {
        Some(later) => format!("it is read again at {}:{}", later.line, later.column),
        None => owner_words(&share.reason).to_string(),
    };
    format!("{}, because {keeper}, and {owner}", share.value)
}

fn way_text(way: &Way) -> String {
    let steps = way.steps.iter().map(|step| match (&step.at, &step.site) {
        (Some(at), Some(site)) => {
            format!("{site} {}:{}:{}", at.file, at.point.line, at.point.column)
        }
        (Some(at), None) => format!("{}:{}:{}", at.file, at.point.line, at.point.column),
        (None, _) => step.function.clone(),
    });
    let mut steps: Vec<String> = steps.collect();
    if way.left_out > 0 {
        let last = steps.len().saturating_sub(1);
        steps.insert(last, format!("{} more calls", way.left_out));
    }
    steps.join(" > ")
}
