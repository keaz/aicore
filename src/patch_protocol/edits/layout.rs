//! The layout of `liyana fmt` for the text that a patch adds (#635).
//!
//! A new text gets this layout before it goes into a file, so it has it also in a file with
//! another one. When the file had the layout before, [`settle`] formats the result as a whole.

use super::{common_ends, places::members_in, Plan, SourceFile, Tail, TextEdit};
use crate::formatter::format_source;
use crate::lexer;

/// The spaces of one level.
const LEVEL: usize = 4;

/// Items without a `module` line.
pub(super) fn items(source: &str) -> String {
    kept(source, || {
        let text = format_source(source, "").ok()?;
        Some(text.trim_end().to_string())
    })
}

/// Members of a trait or of an `impl` block.
pub(super) fn members(source: &str, is_trait: bool) -> String {
    let head = if is_trait {
        "trait Block"
    } else {
        "impl Block"
    };
    kept(source, || {
        members_in(head, source, "").ok()?;
        let text = format_source(&format!("{head} {{\n{source}\n}}\n"), "").ok()?;
        let block = between_braces(&text)?;
        Some(less_indented(block, LEVEL))
    })
}

/// The statements of a function that starts after `indent` spaces.
pub(super) fn body(source: &str, indent: usize) -> String {
    kept(source, || {
        let is_member = indent >= LEVEL;
        let function = format!("fn f() -> () {{\n{source}\n}}\n");
        let text = match is_member {
            true => format!("impl Block {{\n{function}}}\n"),
            false => function,
        };
        let text = format_source(&text, "").ok()?;
        let file = SourceFile::parse("", &text).ok()?;
        let span = file.items().first()?.functions().first()?.body.span;
        let block = between_braces(&text[span.start..span.end])?;
        let levels = 1 + usize::from(is_member);
        Some(less_indented(block, levels * LEVEL))
    })
}

/// The text of a function before its body, for one that starts after `indent` spaces.
pub(super) fn header(source: &str, indent: usize) -> Option<String> {
    const BODY: &str = "{\n    ()\n}";
    let function = format!("{}\n{BODY}", source.trim_end());
    let new = match indent >= LEVEL {
        true => members(&function, false),
        false => items(&function),
    };
    let header = new.strip_suffix(BODY)?.trim_end();
    // The layout can put a comment of the header above the function.
    let word = |text: &str| text.split_whitespace().next().map(str::to_string);
    (word(header) == word(source)).then(|| header.to_string())
}

/// The pattern with its guard and the body of an arm that starts after `indent` spaces. The
/// lines of the body after the first one have the indentation that they have in an arm
/// without one.
pub(super) fn arm(pattern: &str, body: &str, indent: usize) -> (String, String) {
    let laid_out = || {
        // The function and the `match` are two levels.
        let around = (indent / LEVEL).saturating_sub(2);
        let source = format!(
            "fn f() -> () {{\n{}match x {{\n{pattern} => {body}\n}}\n{}}}\n",
            "while true {\n".repeat(around),
            "}\n".repeat(around)
        );
        let text = format_source(&source, "").ok()?;
        let file = SourceFile::parse("", &text).ok()?;
        let function = file.items().first()?.functions().first()?;
        let found = file.matches(function);
        let [arm] = &found.first()?.arms[..] else {
            return None;
        };
        let new_body = &text[arm.body_start..arm.end];
        let levels = around + 2;
        let new = (
            text[arm.start..arm.head_end].to_string(),
            less_indented(new_body, levels * LEVEL),
        );
        let has_all = has_same_comments(pattern, &new.0) && has_same_comments(body, &new.1);
        has_all.then_some(new)
    };
    laid_out().unwrap_or_else(|| (pattern.to_string(), body.to_string()))
}

pub(super) fn ty(source: &str) -> String {
    kept(source, || {
        let text = format_source(&format!("struct Block {{\n    x: {source},\n}}\n"), "").ok()?;
        let line = text.lines().nth(1)?.trim().strip_suffix(',')?;
        Some(line.strip_prefix("x: ")?.to_string())
    })
}

/// A condition of a clause, when it fits on a line.
pub(super) fn condition(source: &str) -> String {
    kept(source, || {
        let text = format!("fn f() -> () requires {source} {{\n    ()\n}}\n");
        let text = format_source(&text, "").ok()?;
        let line = text.lines().next()?.strip_suffix(" {")?;
        Some(line.strip_prefix("fn f() -> () requires ")?.to_string())
    })
}

/// The new form of `source`, or `source` when there is none or a comment got lost.
fn kept(source: &str, new: impl FnOnce() -> Option<String>) -> String {
    new()
        .filter(|new| !new.trim().is_empty() && has_same_comments(source, new))
        .unwrap_or_else(|| source.to_string())
}

fn has_same_comments(left: &str, right: &str) -> bool {
    let comments = |text: &str| {
        let (_, comments, _) = lexer::lex_with_comments(text, "");
        let mut texts: Vec<_> = comments.into_iter().map(|it| it.text).collect();
        texts.sort_unstable();
        texts
    };
    comments(left) == comments(right)
}

fn between_braces(text: &str) -> Option<&str> {
    let inner = &text[text.find('{')? + 1..text.rfind('}')?];
    Some(inner.trim_start_matches('\n').trim_end())
}

fn less_indented(text: &str, spaces: usize) -> String {
    super::map_lines(text, |line| {
        let indent = line.len() - line.trim_start_matches(' ').len();
        line[indent.min(spaces)..].to_string()
    })
}

/// The plan and the new text of a file. When `old` has the layout of `liyana fmt`, the new text
/// has it too, and the edits show it.
pub(in crate::patch_protocol) fn settle(old: &str, new: String, plan: Plan) -> (Plan, String) {
    let is_laid_out = |text: &str| format_source(text, "").is_ok_and(|it| it == text);
    let (Some(first), Some(last)) = (plan.edits.first(), plan.edits.last()) else {
        return (plan, new);
    };
    if !is_laid_out(old) {
        return (plan, new);
    }
    let Some(laid_out) = format_source(&new, "").ok().filter(|text| *text != new) else {
        return (plan, new);
    };

    // One edit for the text from the first edit to the last one, and for what the layout
    // changes around them.
    let (before, after) = common_ends(old, &laid_out);
    let mut start = first.start;
    if before < start {
        start = old[..before].rfind('\n').map_or(0, |at| at + 1);
    }
    let mut end = last.end;
    if old.len() - after > end {
        let line = old[old.len() - after..].find('\n');
        end = line.map_or(old.len(), |at| old.len() - after + at);
    }
    let new_end = laid_out.len() - (old.len() - end);
    let mut messages: Vec<&str> = Vec::new();
    for edit in &plan.edits {
        if !messages.contains(&edit.message.as_str()) {
            messages.push(&edit.message);
        }
    }
    let edit = TextEdit {
        start,
        end,
        replacement: laid_out[start..new_end].to_string(),
        message: messages.join(", "),
    };
    let tail = plan.tail.map(|(key, tail)| {
        let end = (tail.end + laid_out.len()).saturating_sub(new.len());
        (key, Tail { end, ..tail })
    });
    let edits = vec![edit];
    (Plan { edits, tail }, laid_out)
}

/// The text of a new file. A text that is no program stays.
pub(in crate::patch_protocol) fn file(content: &str) -> String {
    kept(content, || format_source(content, "").ok())
}
