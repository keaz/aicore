//! The report as text: one line for each function, and more for the full form.

use std::fmt::Write;

use super::{Details, FunctionCosts, ListEntry, Report, ShareSite, Way};
use crate::list_room::{Count, Reason};

pub fn render(report: &Report) -> String {
    let mut text = String::new();
    let Some(programs) = &report.programs else {
        return "ownership: not computed, because the program has errors\n".to_string();
    };
    if let Some(error) = &report.error {
        let _ = writeln!(text, "ownership: {}", error.message);
        if let Some(name) = error.details.first() {
            let _ = writeln!(text, "help: did you mean `{name}`?");
        }
        return text;
    }
    let mut count = 0;
    let mut unknown = 0;
    for program in programs {
        for function in &program.functions {
            count += 1;
            unknown += usize::from(!function.unknown.is_empty());
            render_function(function, &mut text);
        }
    }
    let functions = if count == 1 { "function" } else { "functions" };
    let _ = write!(text, "ownership: {count} {functions}");
    let _ = match unknown {
        0 => writeln!(text, ", and all of their code is known"),
        _ => writeln!(
            text,
            ", {unknown} with code that the compiler does not know"
        ),
    };
    text
}

fn render_function(function: &FunctionCosts, text: &mut String) {
    let _ = write!(
        text,
        "{}:{}: {}: ",
        function.file, function.line, function.key
    );
    let _ = match (function.possible.as_slice(), function.unknown.as_slice()) {
        ([], []) => writeln!(text, "none"),
        (possible, []) => writeln!(text, "{}", possible.join(", ")),
        ([], unknown) => writeln!(text, "unknown ({})", unknown.join(", ")),
        (possible, unknown) => {
            let (possible, unknown) = (possible.join(", "), unknown.join(", "));
            writeln!(text, "{possible}, and unknown ({unknown})")
        }
    };
    if let Some(details) = &function.details {
        render_details(details, text);
    }
}

fn render_details(details: &Details, text: &mut String) {
    for site in &details.sites {
        let at = site
            .span
            .map_or(String::new(), |it| format!("{}:{} ", it.line, it.column));
        let _ = write!(text, "  {at}{}", site.key);
        let mut parts: Vec<String> = Vec::new();
        for (when, before) in [("always", ""), ("sometimes", "sometimes ")] {
            let operations = site.operations.iter().filter(|(_, it)| **it == when);
            let names: Vec<&str> = operations.map(|(name, _)| *name).collect();
            if !names.is_empty() {
                parts.push(format!("{before}{}", names.join(", ")));
            }
        }
        if !site.calls.is_empty() {
            parts.push(format!("calls {}", site.calls.join(", ")));
        }
        if !site.unknown.is_empty() {
            parts.push(format!("unknown ({})", site.unknown.join(", ")));
        }
        let in_loop = if site.in_loop { "in a loop: " } else { "" };
        let _ = writeln!(text, ": {in_loop}{}", parts.join("; "));
    }
    for share in &details.shares {
        render_share(share, text);
    }
    for list in &details.lists {
        render_list(list, text);
    }
    for drain in &details.drains {
        let _ = writeln!(
            text,
            "  {}:{} repeated {} on '{}' can use one snapshot\n  {}",
            drain.span.line, drain.span.column, drain.next, drain.collection, drain.suggestion
        );
    }
    for (operation, way) in &details.witnesses {
        let _ = writeln!(text, "  {operation}: {}", way_text(way));
    }
    for reason in &details.reasons {
        let name = reason
            .name
            .as_ref()
            .map_or(String::new(), |name| format!(" {name}"));
        let way = reason.witness.as_ref();
        let way = way.map_or(String::new(), |way| format!(": {}", way_text(way)));
        let _ = writeln!(text, "  unknown ({}{name}){way}", reason.reason);
    }
}

fn render_share(share: &ShareSite, text: &mut String) {
    let _ = write!(
        text,
        "  {}:{} second owner of {}: {}",
        share.at.line, share.at.column, share.value, share.kept_by.kind
    );
    if let Some(name) = &share.kept_by.name {
        let _ = write!(text, " '{name}'");
    }
    let _ = write!(text, ", {}", share.reason);
    if let Some(later) = share.later_use {
        let _ = write!(text, " at {}:{}", later.line, later.column);
    }
    let _ = writeln!(text, "{}", if share.in_loop { ", in a loop" } else { "" });
}

fn render_list(list: &ListEntry, text: &mut String) {
    let _ = write!(
        text,
        "  {}:{} a loop fills '{}'",
        list.loop_at.line, list.loop_at.column, list.list
    );
    let _ = match (list.count, &list.bound) {
        (Count::Exact, Some(bound)) => write!(text, " with exactly {bound}"),
        (Count::Exact, None) => write!(text, ", one element on each turn"),
        (Count::AtMost, Some(bound)) => write!(text, " with at most {bound}"),
        (Count::AtMost, None) => write!(text, ", at most one element on each turn"),
        (Count::Unknown, _) => write!(text, ", and the number is not known"),
    };
    if !list.reasons.is_empty() {
        let reasons: Vec<&str> = list.reasons.iter().map(|it| Reason::name(*it)).collect();
        let _ = write!(text, " ({})", reasons.join(", "));
    }
    let _ = match &list.suggestion {
        Some(statement) => writeln!(text, "; before the loop: {statement}"),
        None => writeln!(text),
    };
}

fn way_text(way: &Way) -> String {
    let steps = way.steps.iter().map(|step| {
        let site = step.site.as_deref().unwrap_or_default();
        match &step.at {
            Some(at) => format!("{} {}:{}:{}", site, at.file, at.point.line, at.point.column),
            None => step.function.clone(),
        }
    });
    let mut steps: Vec<String> = steps.collect();
    if way.left_out > 0 {
        let last = steps.len() - 1;
        steps.insert(last, format!("{} more calls", way.left_out));
    }
    steps.join(" > ")
}
