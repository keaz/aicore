//! Where the lines of the formatted text end (#548).
//!
//! The printer writes a list or a chain on one line and marks where the line can end.
//! [`Layout::finish`] then breaks a group that does not fit into [`LINE_WIDTH`], the outer
//! one first.
//!
//! The next run has to give the same text. It sees a list that this run broke as one with a
//! comma behind the last item. The printer writes such a list on several lines from the
//! start ([`Mark::KeptList`]). So a group counts such a list and one that is broken now in
//! the same way: a chain with one is broken, and a list is on one line with one only when it
//! is the only item.

use std::ops::Range;

/// The most characters of a line that can be broken.
pub(super) const LINE_WIDTH: usize = 100;

const INDENT: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GroupKind {
    /// The items between two brackets.
    List,
    /// Operands, calls or clauses, with the operator, the `.` or the keyword at the start of
    /// a line. Also a list that cannot say with a comma that it was broken.
    Chain,
}

#[derive(Debug, Clone, Copy)]
enum Mark {
    /// Behind the opening bracket. The line has this indentation when no group around it is
    /// broken.
    Open { kind: GroupKind, indent: usize },
    /// Before the closing bracket.
    Close,
    /// The line can end here. Then `added` comes before the end, and the next `skipped`
    /// bytes, which are spaces, are not there.
    Break {
        skipped: usize,
        added: &'static str,
        is_last: bool,
    },
    /// The next bytes are the content of a block, with its own lines. `next` is the first
    /// mark behind it.
    Block { length: usize, next: usize },
    /// Like `Block`, for the items of a list that stays on several lines.
    KeptList { length: usize, next: usize },
    /// The next bytes are a token of the source, whose lines stay as they are.
    Token { length: usize },
    /// A comment goes to the end of the line. It does not count for the width.
    Comment,
}

/// The marks of a text, in the order of their offsets.
#[derive(Debug, Default)]
pub(super) struct Layout {
    marks: Vec<(usize, Mark)>,
}

/// The start of a block or of a list on several lines, for [`Layout::end_lines`].
pub(super) struct Lines(usize);

impl Layout {
    pub(super) fn open(&mut self, at: usize, kind: GroupKind, indent: usize) {
        self.marks.push((at, Mark::Open { kind, indent }));
    }

    pub(super) fn close(&mut self, at: usize) {
        self.marks.push((at, Mark::Close));
    }

    /// Before an item, an operator or a clause, which has `skipped` spaces before it.
    pub(super) fn line_break(&mut self, at: usize, skipped: usize) {
        let added = "";
        let is_last = false;
        self.marks.push((
            at,
            Mark::Break {
                skipped,
                added,
                is_last,
            },
        ));
    }

    /// Before the closing bracket, or before the `{` behind the clauses.
    pub(super) fn last_break(&mut self, at: usize, skipped: usize, added: &'static str) {
        let is_last = true;
        self.marks.push((
            at,
            Mark::Break {
                skipped,
                added,
                is_last,
            },
        ));
    }

    pub(super) fn start_block(&mut self, at: usize) -> Lines {
        let (length, next) = (0, 0);
        self.marks.push((at, Mark::Block { length, next }));
        Lines(self.marks.len() - 1)
    }

    pub(super) fn start_kept_list(&mut self, at: usize) -> Lines {
        let (length, next) = (0, 0);
        self.marks.push((at, Mark::KeptList { length, next }));
        Lines(self.marks.len() - 1)
    }

    pub(super) fn end_lines(&mut self, lines: Lines, at: usize) {
        let end = self.marks.len();
        if let Some((from, Mark::Block { length, next } | Mark::KeptList { length, next })) =
            self.marks.get_mut(lines.0)
        {
            (*length, *next) = (at - *from, end);
        }
    }

    pub(super) fn token(&mut self, range: Range<usize>) {
        let length = range.len();
        self.marks.push((range.start, Mark::Token { length }));
    }

    pub(super) fn comment(&mut self, at: usize) {
        self.marks.push((at, Mark::Comment));
    }

    /// The text with its line ends.
    pub(super) fn finish(&self, text: &str) -> String {
        let mut writer = Writer {
            text,
            marks: &self.marks,
            out: String::with_capacity(text.len()),
            column: 0,
            groups: Vec::new(),
        };
        writer.write();
        writer.out
    }
}

struct Group {
    is_broken: bool,
    /// The indentation of the line where the group starts.
    indent: usize,
    /// The lines from here to the last break have one more level.
    is_indented: bool,
}

struct Writer<'t> {
    text: &'t str,
    marks: &'t [(usize, Mark)],
    out: String,
    /// The number of characters in the last line of `out`.
    column: usize,
    /// The groups around the current place.
    groups: Vec<Group>,
}

impl Writer<'_> {
    fn write(&mut self) {
        let mut at = 0;
        let mut token_end = 0;
        for (index, (offset, mark)) in self.marks.iter().enumerate() {
            self.copy(at..*offset, token_end);
            at = at.max(*offset);
            match *mark {
                Mark::Open { kind, indent } => {
                    let group = Group {
                        is_broken: self.is_broken(index, kind),
                        indent: indent + self.shift(),
                        is_indented: false,
                    };
                    self.groups.push(group);
                }
                Mark::Close => drop(self.groups.pop()),
                Mark::Break {
                    skipped,
                    added,
                    is_last,
                } => {
                    let Some(group) = self.groups.last_mut().filter(|it| it.is_broken) else {
                        continue;
                    };
                    group.is_indented = !is_last;
                    let indent = group.indent + if is_last { 0 } else { INDENT };
                    self.out.push_str(added);
                    self.out.push('\n');
                    self.indent(indent);
                    at += skipped;
                }
                Mark::Token { length } => token_end = offset + length,
                Mark::Block { .. } | Mark::KeptList { .. } | Mark::Comment => {}
            }
        }
        self.copy(at..self.text.len(), token_end);
    }

    fn indent(&mut self, indent: usize) {
        self.out.extend(std::iter::repeat_n(' ', indent));
        self.column = indent;
    }

    /// How much farther right a line is than the printer wrote it.
    fn shift(&self) -> usize {
        INDENT * self.groups.iter().filter(|it| it.is_indented).count()
    }

    /// Copies a part of the text. The lines of a token, which ends at `token_end`, do not
    /// move.
    fn copy(&mut self, range: Range<usize>, token_end: usize) {
        let mut at = range.start;
        let text = self.text;
        for line in text.get(range).unwrap_or("").split_inclusive('\n') {
            self.out.push_str(line);
            at += line.len();
            if !line.ends_with('\n') {
                self.column += line.chars().count();
                continue;
            }
            self.column = 0;
            if at >= token_end && !text[at..].starts_with('\n') && at < text.len() {
                self.indent(self.shift());
            }
        }
    }

    fn is_broken(&self, open: usize, kind: GroupKind) -> bool {
        !self.fits(open, None)
            && !(kind == GroupKind::List
                && self
                    .only_list(open)
                    .is_some_and(|list| self.fits(open, Some(list))))
    }

    /// The list at the end of the only item of the group.
    fn only_list(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        let mut found = None;
        let mut index = open + 1;
        loop {
            let (_, mark) = self.marks.get(index)?;
            let mut next = index + 1;
            match mark {
                Mark::Open { kind, .. } => {
                    if depth == 0 && *kind == GroupKind::List {
                        found = Some(index);
                    }
                    depth += 1;
                }
                Mark::KeptList { next: end, .. } => {
                    if depth == 0 {
                        found = Some(index);
                    }
                    next = *end;
                }
                Mark::Block { next: end, .. } => next = *end,
                Mark::Close if depth == 0 => return found,
                Mark::Close => depth -= 1,
                // The first one is before the first item.
                Mark::Break { is_last: false, .. } if depth == 0 && index > open + 1 => {
                    return None;
                }
                _ => {}
            }
            index = next;
        }
    }

    /// Whether the line of the group fits when the group is not broken. With `list`, which is
    /// in the group, the line ends at the first item of this list.
    fn fits(&self, open: usize, list: Option<usize>) -> bool {
        let mut column = self.column;
        let mut at = self.marks[open].0;
        // The groups around `open` which the line did not leave yet.
        let mut around = self.groups.len();
        // The groups in `open`, or behind it, which the line is in.
        let mut depth = 0usize;
        let mut is_inside = true;
        let mut index = open + 1;
        loop {
            let (offset, mark) = match self.marks.get(index) {
                Some((offset, mark)) => (*offset, Some(*mark)),
                None => (self.text.len(), None),
            };
            let part = self.text.get(at..offset).unwrap_or("");
            let line = part.split('\n').next().unwrap_or("");
            column += line.chars().count();
            if column > LINE_WIDTH {
                return false;
            }
            if line.len() < part.len() || (list == Some(index) && mark.is_some()) {
                return true;
            }
            at = at.max(offset);
            index += 1;
            match mark {
                None | Some(Mark::Comment) => return true,
                Some(Mark::Open { .. }) => depth += 1,
                Some(Mark::Close) if depth > 0 => depth -= 1,
                Some(Mark::Close) if is_inside => is_inside = false,
                Some(Mark::Close) => around = around.saturating_sub(1),
                Some(Mark::Break { .. }) if is_inside => {}
                Some(Mark::Break { added, .. }) => {
                    // A group behind `open` can be broken at its first break.
                    let group = around.checked_sub(1).map(|it| &self.groups[it]);
                    if depth > 0 || group.is_none_or(|it| it.is_broken) {
                        return column + added.len() <= LINE_WIDTH;
                    }
                }
                Some(Mark::KeptList { .. }) => return !is_inside,
                Some(Mark::Block { length, next }) => {
                    if !is_inside {
                        return true;
                    }
                    // The line goes on behind the last line of the block.
                    let block = &self.text[offset..offset + length];
                    let last = block.rsplit('\n').next().unwrap_or("");
                    column = self.shift() + last.chars().count();
                    (at, index) = (offset + length, next);
                }
                Some(Mark::Token { length }) => {
                    let mut lines = self.text[offset..offset + length].split('\n');
                    let first = lines.next().unwrap_or("").chars().count();
                    if let Some(last) = lines.next_back() {
                        if column + first > LINE_WIDTH || !is_inside {
                            return column + first <= LINE_WIDTH;
                        }
                        (column, at) = (last.chars().count(), offset + length);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::LINE_WIDTH;
    use crate::formatter::format_source;

    /// The formatted text, which another run does not change and whose lines fit.
    fn fmt(source: &str) -> String {
        let run = |source| format_source(source, "test.aic").unwrap_or_else(|it| panic!("{it}"));
        let once = run(source);
        assert_eq!(run(&once), once, "a second run changes the text");
        for line in once.lines() {
            let code = line.split(" //").next().unwrap_or(line);
            assert!(code.chars().count() <= LINE_WIDTH, "{line}");
        }
        once
    }

    /// `statement` in a function, whose lines have `expected`.
    fn assert_statement(statement: &str, expected: &str) {
        let program = |text: &str| {
            let lines = text.lines().map(|line| match line {
                "" => "\n".to_string(),
                _ => format!("    {line}\n"),
            });
            format!("fn f() -> () {{\n{}}}\n", lines.collect::<String>())
        };
        assert_eq!(fmt(&program(statement)), program(expected));
    }

    #[test]
    fn a_list_with_a_last_comma_stays_on_its_lines() {
        for statement in [
            "let p = P {\n    a: 1,\n    b: 2,\n};",
            "let p = f(\n    1,\n    x: 2,\n);",
            "let p = [\n    1,\n\n    2,\n];",
            "let p = (\n    1,\n    2,\n);",
            "let P {\n    a,\n    b: (\n        c,\n        _,\n    ),\n} = p;",
            "let p = |\n    a: Int,\n    b,\n| a | b;",
            "each(\n    |\n        a: Vec[Int],\n    | -> Int {\n        a.len() | 1\n    },\n    1,\n);",
            "match p {\n    Some(\n        P {\n            a,\n            b,\n        },\n    ) => 1,\n    \
             (\n        1,\n        _,\n    ) => 2,\n};",
        ] {
            assert_statement(statement, statement);
            // Without the comma, and with each item on its line, the list goes on one line.
            let brackets = ["}", ")", "]", "|"];
            let short = brackets.iter().fold(statement.to_string(), |text, bracket| {
                text.replace(&format!(",\n{bracket}"), &format!("\n{bracket}"))
            });
            let has_other_lines = ["match", "let P {\n", "each"];
            if !has_other_lines.iter().any(|it| statement.contains(it)) {
                let formatted = fmt(&format!("fn f() -> () {{\n    {short}\n}}\n"));
                assert_eq!(formatted.lines().count(), 3, "{formatted}");
            }
        }
        for item in [
            "fn f(\n    a: Int,\n    b: Int,\n) -> Int {\n    a\n}\n",
            "struct S(\n    Int,\n    pub Int,\n);\n",
            "enum E {\n    A(\n        Int,\n        Int,\n    ),\n    B {\n        a: Int,\n        b: Int,\n    },\n    C(\n        Int,\n    ),\n}\n",
        ] {
            assert_eq!(fmt(item), item);
        }
    }

    #[test]
    fn a_list_that_does_not_fit_has_a_line_for_each_item() {
        let (a, b) = ("a".repeat(45), "b".repeat(45));
        assert_statement(
            &format!("let p = P {{ a: {a}, b: {b} }};"),
            &format!("let p = P {{\n    a: {a},\n    b: {b},\n}};"),
        );
        assert_statement(
            &format!("send({a}, [{b}, 1]);"),
            &format!("send(\n    {a},\n    [{b}, 1],\n);"),
        );
        // The only item starts on the line of its list.
        assert_statement(
            &format!("let p = Some(Ok(P {{ a: {a}, b: {b} }}));"),
            &format!("let p = Some(Ok(P {{\n    a: {a},\n    b: {b},\n}}));"),
        );
        assert_statement(
            &format!("let p = |{a}: Int, {b}: Int| -> Int {{ {a} | 1 }};"),
            &format!("let p = |\n    {a}: Int,\n    {b}: Int,\n| -> Int {{\n    {a} | 1\n}};"),
        );
        // `..` never has a comma behind it, and the only item of a tuple always has one.
        assert_statement(
            &format!("let P {{ {a}, {b}, .. }} = p;"),
            &format!("let P {{\n    {a},\n    {b},\n    ..\n}} = p;"),
        );
        assert_statement(
            &format!("let t = (f({a}, {b}),);", b = &b[..40]),
            &format!("let t = (\n    f({a}, {b}),\n);", b = &b[..40]),
        );
        assert_eq!(
            fmt(&format!("fn f({a}: Int, {b}: Int) -> Int {{ 1 }}")),
            format!("fn f(\n    {a}: Int,\n    {b}: Int,\n) -> Int {{\n    1\n}}\n")
        );
    }

    #[test]
    fn a_line_can_have_the_whole_width() {
        // `    let x = f(aaa, b);`
        let width = |name: usize| "    let x = f(, b);".len() + name;
        let fits = "a".repeat(LINE_WIDTH - width(0));
        let statement = format!("let x = f({fits}, b);");
        assert_statement(&statement, &statement);
        // A comment does not count.
        let statement = format!("let x = f({fits}, b); // comment");
        assert_statement(&statement, &statement);
        assert_statement(
            &format!("let x = f({fits}a, b);"),
            &format!("let x = f(\n    {fits}a,\n    b,\n);"),
        );
        // The comma behind the last item counts.
        for length in 74..84 {
            let name = "a".repeat(length);
            fmt(&format!(
                "fn f() -> () {{ g(h, [k({name}, b), c, k({name}, b)]); }}"
            ));
        }
    }

    #[test]
    fn a_chain_starts_a_line_before_each_part() {
        let (a, b, c) = ("a".repeat(40), "b".repeat(40), "c".repeat(40));
        assert_statement(
            &format!("let x = {a} + {b} * 2 - {c};"),
            &format!("let x = {a}\n    + {b} * 2\n    - {c};"),
        );
        assert_statement(
            &format!("let x = v.iter().map({a}).filter({b})?.next();"),
            &format!("let x = v.iter()\n    .map({a})\n    .filter({b})?\n    .next();"),
        );
        // Two calls are no chain.
        assert_statement(
            &format!("let x = call({a}).unwrap_or({b} + {c});"),
            &format!("let x = call({a}).unwrap_or(\n    {b} + {c},\n);"),
        );
        assert_statement(
            &format!("if {a} && {b} && {c} {{\n    1\n}} else {{\n    2\n}};"),
            &format!("if {a}\n    && {b}\n    && {c}\n{{\n    1\n}} else {{\n    2\n}};"),
        );
        assert_statement(
            &format!("match x {{\n    A({a}) | A({b}) | A({c}) => 1,\n}};"),
            &format!("match x {{\n    A({a})\n        | A({b})\n        | A({c}) => 1,\n}};"),
        );
        // A list on several lines breaks the chain around it, so the next run sees the same.
        assert_statement(
            &format!("let x = [{a}, {b}, {c}].len() + 1;"),
            &format!("let x = [\n    {a},\n    {b},\n    {c},\n].len()\n    + 1;"),
        );
    }

    #[test]
    fn the_clauses_of_a_head_have_their_own_lines() {
        let a = "a".repeat(38);
        let source = format!(
            "fn f(x: Int) -> Int effects {{ io }} requires x > {a} requires x < {a} {{ x }}
trait T[A] {{ fn m(a: A) -> Int effects {{ io }} capabilities {{ io }} requires {a} > {a}; }}
fn g() -> () {{
    while x < {a} invariant x > {a} invariant {a} > 1 decreases n {{ }}
}}
"
        );
        let expected = format!(
            "fn f(x: Int) -> Int
    effects {{ io }}
    requires x > {a}
    requires x < {a}
{{
    x
}}

trait T[A] {{
    fn m(a: A) -> Int
        effects {{ io }}
        capabilities {{ io }}
        requires {a} > {a};
}}

fn g() -> () {{
    while x < {a}
        invariant x > {a}
        invariant {a} > 1
        decreases n
    {{
    }}
}}
"
        );
        assert_eq!(fmt(&source), expected);
    }

    #[test]
    fn blocks_and_strings_in_a_list_keep_their_lines() {
        let a = "a".repeat(60);
        assert_statement(
            "each(1, |x| {\n    let y = x; // y\n    y\n}, 2);",
            "each(1, |x| {\n    let y = x; // y\n    y\n}, 2);",
        );
        assert_statement(
            &format!("each({a}, {a}, |x| {{\n    let y = x; // y\n\n    y\n}});"),
            &format!(
                "each(\n    {a},\n    {a},\n    |x| {{\n        let y = x; // y\n\n        y\n    }},\n);"
            ),
        );
    }

    #[test]
    fn comments_between_items_stay_there() {
        for statement in [
            "let p = P {\n    // the a\n    a: 1, // one\n\n    b: 2,\n    // the end\n};",
            "let p = f( // open\n    1,\n    g(2), // two\n);",
            "let p = [\n    P {a: 1}, // one\n    P {a: 2}, // two\n];",
            "let p = |\n    a: Int, // the a\n    b: Int,\n| a | b;",
            "each(|a, b| { // open\n    let c = a | b;\n    c\n});",
        ] {
            assert_statement(statement, statement);
        }
        // A comment in an item goes above it.
        assert_statement(
            "let p = f(1, a // the a\n    + b);",
            "let p = f(\n    1,\n    // the a\n    a + b,\n);",
        );
        assert_statement(
            "let p = f((a // the a\n    + b));",
            "// the a\nlet p = f(a + b);",
        );
        let items = "struct S(\n    // number\n    Int, // one\n    Int,\n);\n\nenum E {\n    A {\n        a: Int, // the a\n        b: Int,\n    },\n}\n\nfn f(\n    a: Int, // the a\n    // the b\n    b: Int,\n) -> Int {\n    1\n}\n";
        assert_eq!(fmt(items), items);
    }
}
