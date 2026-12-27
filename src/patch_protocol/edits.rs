//! The edits of one operation of a patch document, for the text of one file.

use std::collections::BTreeMap;

use crate::ast::{self, Expr, ExprKind, Pattern, PatternKind, Stmt};
use crate::lexer::{self, Token, TokenKind};
use crate::parser;
use crate::span::Span;

use super::{
    summarize_error_diagnostics, PatchFieldSpec, PatchFunctionSpec, PatchParamSpec, PatchVisibility,
};

pub(super) mod layout;
mod places;
mod signature;

use places::new_members;
pub(super) use places::new_methods;
pub(super) use signature::NewSignature;

/// What earlier operations put after each anchor, such as an `after_symbol`. The next
/// operation with that anchor puts its text after it, so the order of the document stays.
#[derive(Default)]
pub(super) struct Tails(BTreeMap<String, Tail>);

#[derive(Debug, Clone, Copy)]
pub(super) struct Tail {
    /// The start of the anchor.
    start: usize,
    /// The end of the last text after it.
    end: usize,
}

impl Tails {
    /// Follows the edits of an operation.
    pub fn update(&mut self, plan: &Plan) {
        let moved = |offset: usize, is_end: bool| {
            let mut new = offset;
            for edit in &plan.edits {
                let is_insertion = edit.start == edit.end;
                let new_len = edit.replacement.len();
                if edit.end < offset || edit.end == offset && !(is_end && is_insertion) {
                    new = new + new_len - (edit.end - edit.start);
                } else if edit.start < offset && offset < edit.end {
                    // The text around the place is another one now.
                    new = new - (offset - edit.start) + if is_end { new_len } else { 0 };
                }
            }
            new
        };
        for tail in self.0.values_mut() {
            let end = match &plan.tail {
                // The anchor of the operation is itself a part of this tail, at its end.
                Some((_, new))
                    if (tail.start..tail.end).contains(&new.start)
                        && plan.edits.iter().all(|edit| edit.start >= tail.end) =>
                {
                    new.end
                }
                _ => moved(tail.end, true),
            };
            let start = moved(tail.start, false);
            *tail = Tail { start, end };
        }
        self.0.extend(plan.tail.clone());
    }
}

/// The text of a file, with what the parser and the lexer say about it.
pub(super) struct SourceFile<'a> {
    label: &'a str,
    text: &'a str,
    program: ast::Program,
    /// The range of each item of `program`, with its attributes and its `pub`.
    ranges: Vec<Span>,
    tokens: Vec<Token>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TextEdit {
    pub start: usize,
    pub end: usize,
    pub replacement: String,
    pub message: String,
}

/// The edits of an operation in the order of the text, and what is after its anchor then.
#[derive(Debug, Default)]
pub(super) struct Plan {
    pub edits: Vec<TextEdit>,
    tail: Option<(String, Tail)>,
}

impl Plan {
    fn one(start: usize, end: usize, replacement: String, message: String) -> Self {
        Self {
            edits: vec![TextEdit {
                start,
                end,
                replacement,
                message,
            }],
            tail: None,
        }
    }
}

/// The arm of `add_match_arm`, and the arm that it stands next to.
pub(super) struct NewArm<'a> {
    pub pattern: &'a str,
    pub body: &'a str,
    pub after: Option<&'a str>,
    pub before: Option<&'a str>,
}

/// A `match` with the ranges of its arms.
struct MatchText {
    arms: Vec<ArmText>,
    /// Where the `}` is.
    close: usize,
}

struct ArmText {
    start: usize,
    /// The end of what stands before the `=>`: the pattern and the guard.
    head_end: usize,
    body_start: usize,
    end: usize,
    /// The end of the `,` after the arm.
    comma_end: Option<usize>,
    /// The pattern and the guard as they are written, with single spaces.
    head: String,
    /// The pattern in the form of the compiler, and as it is written.
    patterns: [String; 2],
    /// The guard as it is written.
    guard: Option<String>,
    is_catch_all: bool,
}

/// The name of an item in the source: the name of a constant or of a type alias has a
/// prefix in the syntax tree.
pub(super) fn item_name(item: &ast::Item) -> &str {
    let name = item.name();
    ast::decode_internal_const(name)
        .or_else(|| ast::decode_internal_type_alias(name))
        .unwrap_or(name)
}

impl<'a> SourceFile<'a> {
    /// The error is a text for the person who wrote the patch.
    pub fn parse(label: &'a str, text: &'a str) -> Result<Self, String> {
        let (program, ranges, diagnostics) = parser::parse_with_item_ranges(text, label);
        if diagnostics.iter().any(|diag| diag.is_error()) {
            return Err(summarize_error_diagnostics(&diagnostics));
        }
        Ok(Self {
            label,
            text,
            program: program.ok_or("parser returned no AST")?,
            ranges,
            tokens: lexer::lex(text, label).0,
        })
    }

    pub fn items(&self) -> &[ast::Item] {
        &self.program.items
    }

    /// The items without the ones that the parser makes, such as the struct of a variant
    /// with fields.
    pub fn written_items(&self) -> impl Iterator<Item = &ast::Item> {
        let is_written = |index: usize| index == 0 || self.ranges[index] != self.ranges[index - 1];
        let items = self.items().iter().enumerate();
        items
            .filter(move |(index, _)| is_written(*index))
            .map(|(_, item)| item)
    }

    /// What `item` is, up to its `{` or `;`: `impl Show[Point]`.
    pub fn head_of_item(&self, item: &ast::Item) -> String {
        let text = &self.text[item.span().start..];
        normalize_ws(text.split(['{', ';']).next().unwrap_or(text))
    }

    fn range_of_item(&self, name: &str) -> Option<Span> {
        let index = self.items().iter().position(|it| item_name(it) == name)?;
        self.ranges.get(index).copied()
    }

    /// Whether an operation can name a declaration of this file with `name`.
    pub fn has_item(&self, name: &str) -> bool {
        self.range_of_anchor(name).ok().flatten().is_some()
    }

    /// The range of a declaration that new text goes above or after.
    fn range_of_anchor(&self, name: &str) -> Result<Option<Span>, String> {
        let place = self.place(name)?.map(|it| it.range);
        // The type of the only `impl` block in a file can stand for it.
        Ok(place.or_else(|| self.range_of_item(name)))
    }

    pub fn has_struct(&self, name: &str) -> bool {
        (self.items().iter()).any(|item| matches!(item, ast::Item::Struct(it) if it.name == name))
    }

    pub fn has_function(&self, name: &str) -> bool {
        !self.functions_by_name(name).is_empty()
    }

    fn functions_by_name(&self, target: &str) -> Vec<&ast::Function> {
        if target.contains("::") {
            return self.members_by_name(target);
        }
        let functions = self.items().iter().flat_map(|item| item.functions());
        functions
            .filter(|function| function.name == target)
            .collect()
    }

    /// The one name for a function in this file, however `target` names it.
    pub fn full_name(&self, target: &str) -> String {
        let owner = match self.functions_by_name(target)[..] {
            [found] => self.items().iter().find(|item| {
                let mut functions = item.functions().iter();
                !matches!(item, ast::Item::Function(_))
                    && functions.any(|function| std::ptr::eq(function, found))
            }),
            _ => None,
        };
        match owner {
            Some(owner) => {
                let name = target.rsplit("::").next().unwrap_or(target).trim();
                format!("{}::{name}", self.key_of_item(owner))
            }
            None => target.to_string(),
        }
    }

    fn function(&self, target: &str) -> Result<&ast::Function, String> {
        match self.functions_by_name(target)[..] {
            [] => Err(format!(
                "function `{target}` was not found in {}",
                self.label
            )),
            [function] => Ok(function),
            _ => Err(format!(
                "function `{target}` resolved to multiple declarations in {}; write it with the head of its block, such as `impl Show[Point]::show`",
                self.label
            )),
        }
    }

    /// The tokens that start in a range.
    fn tokens_in(&self, start: usize, end: usize) -> &[Token] {
        let index = |offset| self.tokens.partition_point(|it| it.span.start < offset);
        &self.tokens[index(start)..index(end)]
    }

    /// The end of the line, when nothing but a comment stands between `offset` and it.
    fn free_line_end(&self, offset: usize) -> Option<usize> {
        let rest = self.text[offset..].split('\n').next().unwrap_or_default();
        let text = rest.trim_end();
        match text.trim_start() {
            "" => Some(offset),
            comment if comment.starts_with("//") => Some(offset + text.len()),
            _ => None,
        }
    }

    /// The spaces at the start of the line of `offset`.
    fn indent_at(&self, offset: usize) -> &str {
        let line = self.text[..offset].rfind('\n').map_or(0, |at| at + 1);
        let text = &self.text[line..];
        &text[..text.len() - text.trim_start_matches([' ', '\t']).len()]
    }

    pub fn add_function(
        &self,
        tails: &Tails,
        after_symbol: Option<&str>,
        function: &PatchFunctionSpec,
    ) -> Result<Plan, String> {
        for (field, text) in [
            ("name", &function.name),
            ("return_type", &function.return_type),
            ("body", &function.body),
        ] {
            if text.trim().is_empty() {
                return Err(format!(
                    "add_function requires non-empty `function.{field}`"
                ));
            }
        }
        let name = function.name.trim();
        let mut text = render_function_spec(function)?;
        let is_same = |item: &ast::Item| matches!(item, ast::Item::Function(it) if it.name == name);
        if let Some(block) = self.block_of_member(after_symbol) {
            new_members(&text, block, "add_function")?;
            self.refuse_member(block, name)?;
            text = layout::members(&text, matches!(block, ast::Item::Trait(_)));
        } else if self.items().iter().any(is_same) {
            return Err(format!(
                "function `{name}` already exists in {}",
                self.label
            ));
        } else {
            text = layout::items(&text);
        }
        self.add_after(tails, after_symbol, &text, format!("add function `{name}`"))
    }

    pub fn add_item(
        &self,
        tails: &Tails,
        after_symbol: Option<&str>,
        source: &str,
    ) -> Result<Plan, String> {
        let source = source.trim();
        if let Some(block) = self.block_of_member(after_symbol) {
            let names = new_members(source, block, "add_item")?;
            for name in &names {
                self.refuse_member(block, name)?;
            }
            let names: Vec<_> = names.iter().map(|name| format!("`{name}`")).collect();
            let message = format!("add {} to `{}`", names.join(", "), self.key_of_item(block));
            let source = layout::members(source, matches!(block, ast::Item::Trait(_)));
            return self.add_after(tails, after_symbol, &source, message);
        }
        let new = new_items(source, "add_item")?;
        for item in new.items() {
            let is_same = |it: &ast::Item| {
                std::mem::discriminant(it) == std::mem::discriminant(item)
                    && it.name() == item.name()
            };
            if !matches!(item, ast::Item::Impl(_)) && self.items().iter().any(is_same) {
                return Err(format!(
                    "`{}` already exists in {}",
                    item_name(item),
                    self.label
                ));
            }
        }
        let heads: Vec<_> = (new.written_items())
            .map(|item| match item {
                ast::Item::Impl(_) => format!("`{}`", new.head_of_item(item)),
                _ => format!("`{}`", item_name(item)),
            })
            .collect();
        let message = format!("add {}", heads.join(", "));
        self.add_after(tails, after_symbol, &layout::items(source), message)
    }

    fn refuse_member(&self, block: &ast::Item, name: &str) -> Result<(), String> {
        match block.functions().iter().any(|it| it.name == name) {
            true => Err(format!(
                "`{}::{name}` already exists in {}",
                self.key_of_item(block),
                self.label
            )),
            false => Ok(()),
        }
    }

    /// Puts `new` after an item or a member, or at the end of the file.
    fn add_after(
        &self,
        tails: &Tails,
        symbol: Option<&str>,
        new: &str,
        message: String,
    ) -> Result<Plan, String> {
        let Some(symbol) = symbol else {
            let end = self.text.trim_end().len();
            let gap = if end == 0 { "" } else { "\n\n" };
            let text = format!("{gap}{new}\n");
            return Ok(Plan::one(end, self.text.len(), text, message));
        };
        let key = format!("item {symbol}");
        let Tail { start, end } = match (tails.0.get(&key), self.range_of_anchor(symbol)?) {
            (Some(tail), _) => *tail,
            (None, Some(Span { start, end })) => Tail { start, end },
            (None, None) => {
                return Err(format!(
                    "after_symbol `{symbol}` was not found in {}",
                    self.label
                ))
            }
        };
        let indent = self.indent_at(start);
        let (at, gap) = match self.free_line_end(end) {
            Some(at) => (at, String::new()),
            None => (end, format!("\n\n{indent}")),
        };
        let text = format!("\n\n{}{gap}", indent_lines(new, indent, true));
        let end = at + text.len() - gap.len();
        let tail = Some((key, Tail { start, end }));
        Ok(Plan {
            tail,
            ..Plan::one(at, at, text, message)
        })
    }

    /// Without an edit when the file has the import already.
    pub fn add_import(&self, module: &str) -> Result<Plan, String> {
        let module = module.trim();
        let import = format!("import {module};");
        let path = SourceFile::parse("", &import)
            .ok()
            .filter(|it| it.items().is_empty() && it.program.imports.len() == 1)
            .map(|it| it.program.imports[0].path.join("."));
        if path.as_deref() != Some(module) {
            return Err(format!(
                "`{module}` is not the path of a module such as `app.numbers`"
            ));
        }
        let imports = &self.program.imports;
        if imports.iter().any(|it| it.path.join(".") == module) {
            return Ok(Plan::default());
        }
        let message = format!("import `{module}`");
        let (before, gap) = match (imports.last(), &self.program.module) {
            (Some(last), _) => (last.span, "\n"),
            (None, Some(module)) => (module.span, "\n\n"),
            (None, None) => return Ok(Plan::one(0, 0, format!("{import}\n\n"), message)),
        };
        let semicolon = self.tokens_in(before.end, self.text.len()).first();
        let end = semicolon.map_or(before.end, |token| token.span.end);
        let at = self.free_line_end(end).unwrap_or(end);
        // An empty line follows the imports.
        let rest = self.text[at..].trim_start_matches([' ', '\t', '\r']);
        let is_free = rest.is_empty() || rest.starts_with("\n\n") || rest.starts_with("\n\r\n");
        let end = if is_free || rest == "\n" { "" } else { "\n" };
        let text = format!("{gap}{import}{end}");
        Ok(Plan::one(at, at, text, message))
    }

    /// With `replace`, the item gets `comment` in the place of its old one, or none when
    /// `comment` is empty.
    pub fn add_doc_comment(
        &self,
        symbol: &str,
        comment: &str,
        replace: bool,
    ) -> Result<Plan, String> {
        if comment.trim().is_empty() && !replace {
            return Err("add_doc_comment requires non-empty `text`".to_string());
        }
        let Some(item) = self.range_of_anchor(symbol)? else {
            return Err(format!("`{symbol}` was not found in {}", self.label));
        };
        let start = self.comment_start(item.start);
        if start != item.start && !replace {
            return Err(format!(
                "`{symbol}` has a `///` comment already; `\"replace\": true` replaces it"
            ));
        }
        if comment.trim().is_empty() {
            return match start == item.start {
                true => Err(format!("`{symbol}` has no `///` comment")),
                false => {
                    let message = format!("remove the comment of `{symbol}`");
                    Ok(Plan::one(start, item.start, String::new(), message))
                }
            };
        }
        let before = self.text[..start].trim_end_matches([' ', '\t']);
        let indent = self.indent_at(item.start);
        let is_first = before.is_empty() || before.ends_with('\n');
        let mut text = if is_first { "" } else { "\n" }.to_string();
        for line in comment.trim().lines() {
            text.push_str(format!("/// {line}").trim_end());
            text.push('\n');
            text.push_str(indent);
        }
        let message = match start == item.start {
            true => format!("add a comment to `{symbol}`"),
            false => format!("replace the comment of `{symbol}`"),
        };
        Ok(Plan::one(start, item.start, text, message))
    }

    pub fn replace_function_body(&self, target: &str, body: &str) -> Result<Plan, String> {
        if body.trim().is_empty() {
            return Err("replace_function_body requires non-empty `new_body`".to_string());
        }
        let function = self.function(target)?;
        let span = function.body.span;
        let old = self.text.get(span.start..span.end).unwrap_or_default();
        if !(old.starts_with('{') && old.ends_with('}')) {
            return Err(format!("function `{target}` has no body"));
        }
        let indent = self.indent_at(function.span.start);
        let body = layout::body(body, indent.len());
        let body = indent_lines(&body, &format!("{indent}    "), true);
        let text = format!("{{\n{body}\n{indent}}}");
        let message = format!("replace the body of function `{target}`");
        Ok(Plan::one(span.start, span.end, text, message))
    }

    pub fn add_field(&self, target: &str, field: &PatchFieldSpec) -> Result<Plan, String> {
        let (name, ty) = (field.name.trim(), field.ty.trim());
        if name.is_empty() || ty.is_empty() {
            return Err("add_field requires `field.name` and `field.ty`".to_string());
        }
        let structs = self.items().iter().filter_map(|item| match item {
            ast::Item::Struct(strukt) if strukt.name == target => Some(strukt),
            _ => None,
        });
        let structs: Vec<_> = structs.collect();
        let strukt = match structs[..] {
            [] => return Err(format!("struct `{target}` was not found in {}", self.label)),
            [strukt] => strukt,
            _ => {
                return Err(format!(
                    "multiple struct declarations named `{target}` found in {}",
                    self.label
                ))
            }
        };
        if strukt.fields.iter().any(|entry| entry.name == name) {
            return Err(format!(
                "field `{name}` already exists on struct `{target}`"
            ));
        }
        let text = &self.text[strukt.span.start..strukt.span.end];
        let close = text
            .rfind('}')
            .map(|at| strukt.span.start + at)
            .ok_or_else(|| format!("failed to locate closing brace for struct `{target}`"))?;
        let entry = format!("{name}: {}", layout::ty(ty));
        let message = format!("add field `{name}` to struct `{target}`");
        let Some(last) = strukt.fields.last() else {
            let text = format!("\n    {entry},\n");
            return Ok(Plan::one(close, close, text, message));
        };
        let (end, comma_end) = self.end_of_entry(last.span.start, close);
        let indent = self.indent_at(last.span.start);
        let (edits, _) = self.add_entry(end, comma_end, close, indent, &entry, &message);
        Ok(Plan { edits, tail: None })
    }

    /// The end of a field or an arm that starts at `start`, and of the `,` after it.
    /// `limit` is the start of the next one, or the `}`.
    fn end_of_entry(&self, start: usize, limit: usize) -> (usize, Option<usize>) {
        match self.tokens_in(start, limit) {
            [.., last, comma] if matches!(comma.kind, TokenKind::Comma) => {
                (last.span.end, Some(comma.span.end))
            }
            [.., last] => (last.span.end, None),
            [] => (start, None),
        }
    }

    /// Adds a field or an arm after the one that ends at `end`. Returns the edits and
    /// the end of `entry` in the new text.
    fn add_entry(
        &self,
        end: usize,
        comma_end: Option<usize>,
        close: usize,
        indent: &str,
        entry: &str,
        message: &str,
    ) -> (Vec<TextEdit>, usize) {
        let edit = |at: usize, replacement: String| TextEdit {
            start: at,
            end: at,
            replacement,
            message: message.to_string(),
        };
        let mut edits = Vec::new();
        let after = comma_end.unwrap_or(end);
        let mut comma = if comma_end.is_some() { "" } else { "," };
        let (at, before, last) = match self.free_line_end(after) {
            Some(at) => {
                if at != after && !comma.is_empty() {
                    // The comma goes before the comment, the entry after it.
                    edits.push(edit(after, comma.to_string()));
                    comma = "";
                }
                (at, format!("{comma}\n{indent}"), ",")
            }
            None => {
                let is_last = self.tokens_in(after, close).is_empty();
                let last = if is_last && comma_end.is_none() {
                    ""
                } else {
                    ","
                };
                (after, format!("{comma} "), last)
            }
        };
        let new_end = at + edits.len() + before.len() + entry.len();
        edits.push(edit(at, format!("{before}{entry}{last}")));
        (edits, new_end)
    }

    /// The `match` expressions that are written in a function, the outer one first.
    fn matches(&self, function: &ast::Function) -> Vec<MatchText> {
        let mut found = Vec::new();
        collect_matches_from_block(&function.body, &mut found);
        // `let .. else` is a `match` in the syntax tree too.
        found.retain(|expr| {
            let token = self.tokens_in(expr.span.start, expr.span.end).first();
            token.is_some_and(|it| matches!(it.kind, TokenKind::KwMatch))
        });
        found.iter().map(|expr| self.match_text(expr)).collect()
    }

    fn match_text(&self, expr: &Expr) -> MatchText {
        let close = expr.span.end - 1;
        let ExprKind::Match { arms, .. } = &expr.kind else {
            unreachable!("only a match is collected")
        };
        let starts = arms.iter().skip(1).map(|arm| arm.span.start);
        let limits = starts.chain(std::iter::once(close));
        let arms = arms.iter().zip(limits).map(|(arm, limit)| {
            let start = arm.span.start;
            let known = arm.guard.as_ref().map_or(arm.pattern.span, |it| it.span);
            let tokens = self.tokens_in(known.end, limit);
            let arrow = tokens
                .iter()
                .position(|it| matches!(it.kind, TokenKind::FatArrow));
            let tokens = &tokens[arrow.unwrap_or(0)..];
            let head_end = tokens.first().map_or(known.end, |it| it.span.start);
            let head = self.text[start..head_end].trim_end();
            let pattern = &self.text[arm.pattern.span.start..arm.pattern.span.end];
            let guard = head[arm.pattern.span.end - start..].trim_start();
            let guard = arm.guard.as_ref().map(|_| normalize_ws(guard));
            let (end, comma_end) = self.end_of_entry(start, limit);
            ArmText {
                start,
                head_end: start + head.len(),
                body_start: tokens
                    .get(1)
                    .map_or(arm.body.span.start, |it| it.span.start),
                end,
                comma_end,
                head: normalize_ws(head),
                patterns: [render_pattern(&arm.pattern), pattern.to_string()]
                    .map(|it| normalize_ws(&it)),
                is_catch_all: guard.is_none() && is_catch_all(&arm.pattern),
                guard,
            }
        });
        MatchText {
            arms: arms.collect(),
            close,
        }
    }

    fn match_at(&self, target: &str, index: usize) -> Result<MatchText, String> {
        let mut matches = self.matches(self.function(target)?);
        if index >= matches.len() {
            return Err(format!(
                "match_index {index} is out of range for function `{target}` ({} match expression(s))",
                matches.len()
            ));
        }
        Ok(matches.swap_remove(index))
    }

    pub fn modify_match_arm(
        &self,
        target: &str,
        match_index: usize,
        arm_pattern: &str,
        new_pattern: Option<&str>,
        new_body: Option<&str>,
    ) -> Result<Plan, String> {
        let operation = "modify_match_arm";
        require(operation, "target_function", Some(target))?;
        require(operation, "arm_pattern", Some(arm_pattern))?;
        require(operation, "new_pattern", new_pattern)?;
        require(operation, "new_body", new_body)?;
        if new_pattern.is_none() && new_body.is_none() {
            return Err("modify_match_arm requires `new_pattern` or `new_body`".to_string());
        }
        let place = format!("match {match_index} of `{target}`");
        let found = self.match_at(target, match_index)?;
        let index = found.arm(arm_pattern, &place)?;
        let arm = &found.arms[index];
        let mut edits = Vec::new();
        let old = (
            &self.text[arm.start..arm.head_end],
            &self.text[arm.body_start..arm.end],
        );
        let (pattern, body) = layout::arm(
            new_pattern.unwrap_or(old.0).trim(),
            new_body.unwrap_or(old.1).trim(),
            self.indent_at(arm.start).len(),
        );
        if let Some(pattern) = new_pattern.map(|_| pattern.as_str()) {
            if let Some(guard) = arm.guard.as_ref().filter(|_| !arm.is_head(arm_pattern)) {
                return Err(format!(
                    "the arm `{arm_pattern}` has the guard `{guard}`; write it in `arm_pattern`, and in `new_pattern` to keep it"
                ));
            }
            let mut others = found.arms.iter().enumerate();
            if others.any(|(at, it)| at != index && it.is_head(pattern)) {
                return Err(format!("{place} has an arm `{pattern}` already"));
            }
            edits.push(TextEdit {
                start: arm.start,
                end: arm.head_end,
                replacement: pattern.to_string(),
                message: format!(
                    "change the pattern `{arm_pattern}` in function `{target}` (match #{match_index})"
                ),
            });
        }
        if new_body.is_some() {
            let is_last = index + 1 == found.arms.len();
            // Only a body that ends in `}` can stand before the next arm without a comma.
            let comma = if arm.comma_end.is_none() && !is_last {
                ","
            } else {
                ""
            };
            let body = indent_lines(&body, self.indent_at(arm.start), false);
            edits.push(TextEdit {
                start: arm.body_start,
                end: arm.end,
                replacement: format!("{body}{comma}"),
                message: format!(
                    "modify match arm `{arm_pattern}` in function `{target}` (match #{match_index})"
                ),
            });
        }
        Ok(Plan { edits, tail: None })
    }

    pub fn add_match_arm(
        &self,
        tails: &Tails,
        target: &str,
        match_index: usize,
        arm: &NewArm,
    ) -> Result<Plan, String> {
        let operation = "add_match_arm";
        require(operation, "target_function", Some(target))?;
        require(operation, "arm_pattern", Some(arm.pattern))?;
        require(operation, "body", Some(arm.body))?;
        require(operation, "after_pattern", arm.after)?;
        require(operation, "before_pattern", arm.before)?;
        let pattern = arm.pattern.trim();
        let place = format!("match {match_index} of `{target}`");
        let found = self.match_at(target, match_index)?;
        if found.arms.iter().any(|arm| arm.is_head(pattern)) {
            return Err(format!(
                "{place} has an arm `{pattern}` already; change it with modify_match_arm"
            ));
        }
        let message =
            format!("add match arm `{pattern}` to function `{target}` (match #{match_index})");
        let mut tail = None;
        // The number of arms before the new one.
        let count = match (arm.after, arm.before) {
            (Some(_), Some(_)) => {
                return Err("add_match_arm takes `after_pattern` or `before_pattern`".to_string())
            }
            (Some(after), None) => {
                let key = format!("arm {target} {match_index} {}", normalize_ws(after));
                let (count, start) = match tails.0.get(&key) {
                    Some(Tail { start, end }) => {
                        (found.arms.partition_point(|arm| arm.start < *end), *start)
                    }
                    None => {
                        let index = found.arm(after, &place)?;
                        (index + 1, found.arms[index].start)
                    }
                };
                tail = Some((key, start));
                count
            }
            (None, Some(before)) => found.arm(before, &place)?,
            // An arm after one that takes every value would never run.
            (None, None) => {
                let catch_all = found.arms.iter().position(|arm| arm.is_catch_all);
                catch_all.unwrap_or(found.arms.len())
            }
        };
        let entry = |indent: &str| {
            let (pattern, body) = layout::arm(pattern, arm.body.trim(), indent.len());
            format!("{pattern} => {}", indent_lines(&body, indent, false))
        };
        if let Some(arm) = count.checked_sub(1).map(|index| &found.arms[index]) {
            let indent = self.indent_at(arm.start);
            let entry = entry(indent);
            let (edits, end) = self.add_entry(
                arm.end,
                arm.comma_end,
                found.close,
                indent,
                &entry,
                &message,
            );
            return Ok(Plan {
                edits,
                tail: tail.map(|(key, start)| (key, Tail { start, end })),
            });
        }
        let Some(first) = found.arms.first() else {
            let indent = self.indent_at(found.close);
            let entry = entry(&format!("{indent}    "));
            let text = format!("\n{indent}    {entry},\n{indent}");
            return Ok(Plan::one(found.close, found.close, text, message));
        };
        let indent = self.indent_at(first.start);
        let line = self.text[..first.start].rfind('\n').map_or(0, |at| at + 1);
        let gap = match self.text[line..first.start].trim().is_empty() {
            true => format!("\n{indent}"),
            false => " ".to_string(),
        };
        let text = format!("{},{gap}", entry(indent));
        Ok(Plan::one(first.start, first.start, text, message))
    }
}

impl MatchText {
    /// The arm that `name` stands for: what is written before its `=>`, or its pattern
    /// alone when only one arm has that pattern.
    fn arm(&self, name: &str, place: &str) -> Result<usize, String> {
        if let Some(index) = self.arms.iter().position(|arm| arm.is_head(name)) {
            return Ok(index);
        }
        let name = normalize_ws(name);
        let indexes = 0..self.arms.len();
        let found: Vec<_> = indexes
            .filter(|index| self.arms[*index].patterns.contains(&name))
            .collect();
        match found[..] {
            [index] => Ok(index),
            [] => Err(format!(
                "pattern `{name}` was not found in {place}; available arms: {}",
                heads(self.arms.iter())
            )),
            _ => Err(format!(
                "pattern `{name}` stands for more than one arm in {place}; write the guard too: {}",
                heads(found.iter().map(|index| &self.arms[*index]))
            )),
        }
    }
}

fn heads<'a>(arms: impl Iterator<Item = &'a ArmText>) -> String {
    let heads: Vec<_> = arms.map(|arm| arm.head.as_str()).collect();
    heads.join(", ")
}

impl ArmText {
    /// Whether `text` is all that stands before the `=>`.
    fn is_head(&self, text: &str) -> bool {
        let text = normalize_ws(text);
        let mut forms = self.patterns.iter().map(|pattern| match &self.guard {
            Some(guard) => format!("{pattern} {guard}"),
            None => pattern.clone(),
        });
        self.head == text || forms.any(|form| form == text)
    }
}

/// The items in the `source` of an operation.
pub(super) fn new_items<'a>(source: &'a str, operation: &str) -> Result<SourceFile<'a>, String> {
    let new = SourceFile::parse("source", source)
        .map_err(|error| format!("`source` of {operation} has errors: {error}"))?;
    if new.program.module.is_some() || !new.program.imports.is_empty() {
        return Err(format!(
            "`source` of {operation} can have no `module` and no `import`"
        ));
    }
    if new.items().is_empty() {
        return Err(format!(
            "`source` of {operation} has no item, such as a `const` or a struct"
        ));
    }
    Ok(new)
}

impl PatchParamSpec {
    fn is_receiver(&self) -> bool {
        matches!(self.name.trim(), "self" | "&self" | "&mut self")
    }

    /// The parameter as a program writes it. Only a receiver can be without a type.
    fn text(&self) -> Result<String, String> {
        match (self.name.trim(), self.ty.trim()) {
            ("", _) => Err("each parameter needs a `name`".to_string()),
            (name, "") if self.is_receiver() => Ok(name.to_string()),
            (name, "") => Err(format!("the parameter `{name}` needs a `ty`")),
            (name, ty) => Ok(format!("{name}: {}", layout::ty(ty))),
        }
    }
}

fn require(operation: &str, field: &str, text: Option<&str>) -> Result<(), String> {
    match text {
        Some(text) if text.trim().is_empty() => {
            Err(format!("{operation} requires non-empty `{field}`"))
        }
        _ => Ok(()),
    }
}

fn is_catch_all(pattern: &Pattern) -> bool {
    match &pattern.kind {
        PatternKind::Wildcard | PatternKind::Var(_) => true,
        PatternKind::Binding { pattern, .. } => is_catch_all(pattern),
        PatternKind::Or { patterns } => patterns.iter().any(is_catch_all),
        _ => false,
    }
}

fn render_function_spec(function: &PatchFunctionSpec) -> Result<String, String> {
    let params = function.params.iter().map(PatchParamSpec::text);
    let params = params.collect::<Result<Vec<_>, _>>()?;
    let visibility = match function.visibility {
        PatchVisibility::Private => "",
        PatchVisibility::Public => "pub ",
        PatchVisibility::Crate => "pub(crate) ",
    };
    let mut signature = format!(
        "{visibility}fn {}({}) -> {}",
        function.name.trim(),
        params.join(", "),
        function.return_type.trim()
    );
    for (clause, names) in [
        ("effects", &function.effects),
        ("capabilities", &function.capabilities),
    ] {
        let names = names.iter().map(|name| name.trim());
        let names: Vec<_> = names.filter(|name| !name.is_empty()).collect();
        if !names.is_empty() {
            signature.push_str(&format!(" {clause} {{ {} }}", names.join(", ")));
        }
    }
    for (clause, condition) in [
        ("requires", &function.requires),
        ("ensures", &function.ensures),
    ] {
        let condition = condition.as_deref().unwrap_or_default().trim();
        if !condition.is_empty() {
            signature.push_str(&format!(" {clause} {condition}"));
        }
    }
    let body = indent_lines(&function.body, "    ", true);
    Ok(format!("{signature} {{\n{body}\n}}"))
}

/// Puts `indent` before each line, or before each one but the first. A line that starts
/// in a string stays as it is, because its spaces are a part of the string.
fn indent_lines(text: &str, indent: &str, with_first: bool) -> String {
    let mut is_first = true;
    map_lines(text, |line| {
        let is_free = line.trim().is_empty() || is_first && !with_first;
        is_first = false;
        let indent = if is_free { "" } else { indent };
        format!("{indent}{}", line.trim_end())
    })
}

/// Gives each line a new text, but not one that starts in a string.
fn map_lines(text: &str, mut new: impl FnMut(&str) -> String) -> String {
    let (tokens, _) = lexer::lex(text, "");
    let is_in_string = |start: usize| {
        let index = tokens.partition_point(|token| token.span.end <= start);
        tokens
            .get(index)
            .is_some_and(|token| token.span.start < start)
    };
    let mut out = String::new();
    let mut start = 0;
    for line in text.lines() {
        if start > 0 {
            out.push('\n');
        }
        match is_in_string(start) {
            true => out.push_str(line),
            false => out.push_str(&new(line)),
        }
        start += text[start..].find('\n').map_or(0, |at| at + 1);
    }
    out
}

fn collect_matches_from_block<'a>(block: &'a ast::Block, out: &mut Vec<&'a Expr>) {
    for stmt in &block.stmts {
        match stmt {
            Stmt::Let { expr, .. } | Stmt::Expr { expr, .. } | Stmt::Assert { expr, .. } => {
                collect_matches(expr, out)
            }
            Stmt::Assign { path, expr, .. } => {
                for index in ast::place_index_exprs(path) {
                    collect_matches(index, out);
                }
                collect_matches(expr, out);
            }
            Stmt::Return { expr, .. } => {
                if let Some(expr) = expr {
                    collect_matches(expr, out);
                }
            }
        }
    }

    if let Some(tail) = &block.tail {
        collect_matches(tail, out);
    }
}

fn collect_matches<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) {
    match &expr.kind {
        ExprKind::Match { expr: inner, arms } => {
            out.push(expr);
            collect_matches(inner, out);
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    collect_matches(guard, out);
                }
                collect_matches(&arm.body, out);
            }
        }
        ExprKind::Call { callee, args, .. } => {
            collect_matches(callee, out);
            for arg in args {
                collect_matches(arg, out);
            }
        }
        ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                collect_matches(arg, out);
            }
        }
        ExprKind::Closure { body, .. } => collect_matches_from_block(body, out),
        ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            collect_matches(cond, out);
            collect_matches_from_block(then_block, out);
            collect_matches_from_block(else_block, out);
        }
        ExprKind::While { cond, body, .. } => {
            collect_matches(cond, out);
            collect_matches_from_block(body, out);
        }
        ExprKind::Loop { body, .. } => collect_matches_from_block(body, out),
        ExprKind::Break { expr, .. } | ExprKind::Return { expr } => {
            if let Some(expr) = expr {
                collect_matches(expr, out);
            }
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            collect_matches(lhs, out);
            collect_matches(rhs, out);
        }
        ExprKind::Unary { expr, .. }
        | ExprKind::Borrow { expr, .. }
        | ExprKind::Await { expr }
        | ExprKind::Try { expr } => collect_matches(expr, out),
        ExprKind::UnsafeBlock { block } | ExprKind::Block { block } => {
            collect_matches_from_block(block, out)
        }
        ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                collect_matches(value, out);
            }
        }
        ExprKind::FieldAccess { base, .. } => collect_matches(base, out),
        ExprKind::Continue { .. }
        | ExprKind::Int(..)
        | ExprKind::Float(..)
        | ExprKind::Bool(_)
        | ExprKind::Char(_)
        | ExprKind::String(_)
        | ExprKind::Unit
        | ExprKind::Var(_) => {}
    }
}

fn render_pattern(pattern: &Pattern) -> String {
    match &pattern.kind {
        PatternKind::Wildcard => "_".to_string(),
        PatternKind::Var(name) => name.clone(),
        PatternKind::Int(value, ..) => value.to_string(),
        PatternKind::Bool(value) => value.to_string(),
        PatternKind::Char(value) => format!("{:?}", value),
        PatternKind::String(value) => format!("\"{}\"", value),
        PatternKind::Unit => "()".to_string(),
        PatternKind::Float(value) => format!("{value:?}"),
        PatternKind::Range {
            start,
            end,
            inclusive,
        } => ast::render_range_pattern(start.as_ref(), end.as_ref(), *inclusive),
        PatternKind::Binding { name, pattern } => format!("{name} @ {}", render_pattern(pattern)),
        PatternKind::Or { patterns } => patterns
            .iter()
            .map(render_pattern)
            .collect::<Vec<_>>()
            .join(" | "),
        PatternKind::Variant { name, args } => {
            if args.is_empty() {
                name.clone()
            } else {
                let args: Vec<_> = args.iter().map(render_pattern).collect();
                format!("{name}({})", args.join(", "))
            }
        }
        PatternKind::Struct {
            name,
            fields,
            has_rest,
        } => {
            let mut rendered = fields
                .iter()
                .map(|field| format!("{}: {}", field.name, render_pattern(&field.pattern)))
                .collect::<Vec<_>>();
            if *has_rest {
                rendered.push("..".to_string());
            }
            format!("{} {{ {} }}", name, rendered.join(", "))
        }
    }
}

/// How many bytes two texts have in common at their start, and then at their end.
fn common_ends(left: &str, right: &str) -> (usize, usize) {
    let before = left.char_indices().zip(right.chars());
    let before = before.take_while(|((_, left), right)| left == right);
    let before = before.last().map_or(0, |((at, it), _)| at + it.len_utf8());
    let most = left.len().min(right.len()) - before;
    let after = left.chars().rev().zip(right.chars().rev());
    let after = after.take_while(|(left, right)| left == right);
    let mut len = 0;
    for (it, _) in after {
        if len + it.len_utf8() > most {
            break;
        }
        len += it.len_utf8();
    }
    (before, len)
}

pub(super) fn normalize_ws(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}
