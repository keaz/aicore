//! `replace_signature`: the parts of a function before its body.

use super::places::plan_of;
use super::{indent_lines, layout, normalize_ws, Plan, SourceFile, TextEdit};
use crate::ast;
use crate::lexer::{Token, TokenKind};
use crate::patch_protocol::PatchParamSpec;

/// The new parts. What is `None` stays, and an empty clause goes away.
pub(in crate::patch_protocol) struct NewSignature<'a> {
    pub params: Option<&'a [PatchParamSpec]>,
    pub return_type: Option<&'a str>,
    pub effects: Option<&'a [String]>,
    pub capabilities: Option<&'a [String]>,
    pub requires: Option<&'a str>,
    pub ensures: Option<&'a str>,
}

/// The clauses in the order of the grammar.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Clause {
    Where,
    Effects,
    Capabilities,
    Requires,
    Ensures,
    Decreases,
}

/// A clause of a header with its place.
struct ClauseText {
    clause: Clause,
    start: usize,
    end: usize,
}

impl SourceFile<'_> {
    pub fn replace_signature(&self, target: &str, new: &NewSignature) -> Result<Plan, String> {
        let is_empty = new.params.is_none()
            && new.return_type.is_none()
            && new.effects.is_none()
            && new.capabilities.is_none()
            && new.requires.is_none()
            && new.ensures.is_none();
        if is_empty {
            return Err(
                "replace_signature requires `params`, `return_type`, `effects`, `capabilities`, `requires` or `ensures`"
                    .to_string(),
            );
        }
        let function = self.function(target)?;
        let header = self.tokens_in(function.span.start, function.body.span.start);
        let (open, close) = parameter_list(header)
            .ok_or_else(|| format!("the parameters of `{target}` were not found"))?;
        let mut edits = Vec::new();
        let mut edit = |start: usize, end: usize, replacement: String, part: &str| {
            edits.push(TextEdit {
                start,
                end,
                replacement,
                message: format!("change {part} of function `{target}`"),
            });
        };

        if let Some(params) = new.params {
            if let Some(text) = self.parameters(function, params)? {
                let (start, end) = (header[open].span.end, header[close].span.start);
                edit(start, end, text, "the parameters");
            }
        }

        let arrow = header.get(close + 1);
        let has_arrow = arrow.is_some_and(|it| matches!(it.kind, TokenKind::Arrow));
        let result_end = match has_arrow {
            true => function.ret_type.span.end,
            false => header[close].span.end,
        };
        if let Some(ty) = new.return_type.map(str::trim) {
            if ty.is_empty() {
                return Err("replace_signature requires non-empty `return_type`".to_string());
            }
            let start = arrow
                .filter(|_| has_arrow)
                .map_or(result_end, |it| it.span.start);
            let text = result_text(has_arrow, &layout::ty(ty));
            edit(start, result_end, text, "the result");
        }

        let clauses = clauses(self.tokens_in(result_end, function.body.span.start));
        let indent = self.indent_at(function.span.start);
        // A clause on a line of its own shows where the others go.
        let own_line = clauses.iter().find_map(|it| {
            let spaces = self.space_before(it.start);
            spaces.contains('\n').then(|| spaces.to_string())
        });
        let gap = own_line.unwrap_or_else(|| " ".to_string());
        let names = |names: &[String]| {
            let names = names.iter().map(|it| it.trim()).filter(|it| !it.is_empty());
            let names = names.collect::<Vec<_>>().join(", ");
            (!names.is_empty()).then(|| format!("{{ {names} }}"))
        };
        let condition = |text: &str| {
            let text = layout::condition(text.trim());
            let text = indent_lines(&text, &format!("{indent}        "), false);
            (!text.is_empty()).then_some(text)
        };
        let parts = [
            (Clause::Effects, "effects", new.effects.map(names)),
            (
                Clause::Capabilities,
                "capabilities",
                new.capabilities.map(names),
            ),
            (Clause::Requires, "requires", new.requires.map(condition)),
            (Clause::Ensures, "ensures", new.ensures.map(condition)),
        ];
        for (clause, word, text) in parts {
            let Some(text) = text else {
                continue;
            };
            let part = format!("`{word}`");
            let mut old = clauses.iter().filter(|it| it.clause == clause);
            if let Some(text) = text {
                let text = format!("{word} {text}");
                match old.next() {
                    Some(first) => edit(first.start, first.end, text, &part),
                    None => {
                        let before = clauses.iter().rev().find(|it| it.clause < clause);
                        let at = before.map_or(result_end, |it| it.end);
                        edit(at, at, format!("{gap}{text}"), &part);
                    }
                }
            }
            // Several clauses of one kind count together, so the new one replaces them all.
            for rest in old {
                let start = rest.start - self.space_before(rest.start).len();
                edit(start, rest.end, String::new(), &part);
            }
        }
        let plan = plan_of(self.text, edits);
        // From the `pub` on, which the function does not have in its span.
        let word = header.iter().find(|it| matches!(it.kind, TokenKind::KwFn));
        let word = word.map_or(function.span.start, |it| it.span.start);
        let line = self.text[..word].rfind('\n').map_or(0, |at| at + 1);
        Ok(self.with_header_layout(plan, line + indent.len(), function.body.span.start))
    }

    /// When the header between `start` and `end` has the layout of `liyana fmt`, it also has it
    /// after the plan. Another header changes only in the parts of the plan.
    fn with_header_layout(&self, plan: Plan, start: usize, end: usize) -> Plan {
        let (Some(first), Some(last)) = (plan.edits.first(), plan.edits.last()) else {
            return plan;
        };
        if first.start < start || last.end > end {
            return plan;
        }
        let indent = self.indent_at(start);
        let old = &self.text[start..end];
        let laid_out = |header: &str| {
            let header = layout::header(header, indent.len())?;
            Some(indent_lines(&header, indent, false))
        };
        if laid_out(old).as_deref() != Some(old.trim_end()) {
            return plan;
        }
        let mut new = old.to_string();
        for edit in plan.edits.iter().rev() {
            let range = edit.start - start..edit.end - start;
            new.replace_range(range, &edit.replacement);
        }
        match laid_out(&new).filter(|it| *it != new.trim_end()) {
            Some(mut header) => {
                // A header of more than one line has the `{` on a line of its own.
                let is_free = matches!(self.text.as_bytes().get(end), Some(b'{'));
                match is_free && header.contains('\n') {
                    true => header.push_str(&format!("\n{indent}")),
                    false if is_free => header.push(' '),
                    false => {}
                }
                let messages: Vec<_> = plan.edits.iter().map(|it| it.message.as_str()).collect();
                Plan::one(start, end, header, messages.join(", "))
            }
            None => plan,
        }
    }

    /// The new list, or nothing when it has the parameters that are there. The receiver of a
    /// method stays, and a parameter with the same name and type stays as it is written.
    fn parameters(
        &self,
        function: &ast::Function,
        params: &[PatchParamSpec],
    ) -> Result<Option<String>, String> {
        let old = |param: &ast::Param| {
            let start = param.attrs.first().map_or(param.span.start, |attr| {
                attr.span.start.min(param.span.start)
            });
            &self.text[start..param.span.end]
        };
        let is_receiver = |param: &&ast::Param| param.name == "self";
        let mut texts: Vec<String> = Vec::new();
        let receiver = function.params.first().filter(is_receiver);
        texts.extend(receiver.map(|it| old(it).to_string()));
        let first = texts.len();
        let mut is_same_list = function.params.len() == first + params.len();
        for (index, param) in params.iter().enumerate() {
            if param.is_receiver() {
                return Err(
                    "`params` of replace_signature has no `self`: the receiver of a method stays"
                        .to_string(),
                );
            }
            let text = param.text()?;
            let is_same = |it: &&ast::Param| {
                let ty = &self.text[it.ty.span.start..it.ty.span.end];
                it.name == param.name.trim() && normalize_ws(ty) == normalize_ws(&param.ty)
            };
            let same = function.params.iter().find(is_same);
            is_same_list &= function.params.get(first + index).filter(is_same).is_some();
            texts.push(same.map_or(text, |it| old(it).to_string()));
        }
        Ok((!is_same_list).then(|| texts.join(", ")))
    }

    /// The spaces and line breaks before `at`.
    fn space_before(&self, at: usize) -> &str {
        let text = &self.text[..at];
        &text[text.trim_end().len()..]
    }
}

fn result_text(has_arrow: bool, ty: &str) -> String {
    match has_arrow {
        true => format!("-> {ty}"),
        false => format!(" -> {ty}"),
    }
}

/// The indexes of the `(` and the `)` around the parameters.
fn parameter_list(header: &[Token]) -> Option<(usize, usize)> {
    let name = header
        .iter()
        .position(|it| matches!(it.kind, TokenKind::KwFn))?;
    let mut depth = 0usize;
    let mut open = None;
    for (index, token) in header.iter().enumerate().skip(name) {
        match token.kind {
            TokenKind::LParen if depth == 0 => {
                open = Some(index);
                depth = 1;
            }
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.saturating_sub(1);
                if let (0, Some(open)) = (depth, open) {
                    return Some((open, index));
                }
            }
            _ => {}
        }
    }
    None
}

/// The clauses in the tokens between the result and the body.
fn clauses(tokens: &[Token]) -> Vec<ClauseText> {
    let mut found: Vec<ClauseText> = Vec::new();
    let mut depth = 0usize;
    let mut is_after_word = false;
    for token in tokens {
        let clause = match &token.kind {
            TokenKind::KwWhere => Some(Clause::Where),
            TokenKind::KwEffects => Some(Clause::Effects),
            TokenKind::KwCapabilities => Some(Clause::Capabilities),
            TokenKind::KwRequires => Some(Clause::Requires),
            TokenKind::KwEnsures => Some(Clause::Ensures),
            // The word is a name in an expression.
            TokenKind::Ident(word) if word == "decreases" && !is_after_word => {
                Some(Clause::Decreases)
            }
            _ => None,
        };
        let clause = clause.filter(|_| depth == 0);
        is_after_word = clause.is_some();
        match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
            TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                depth = depth.saturating_sub(1)
            }
            _ => {}
        }
        match (clause, found.last_mut()) {
            (Some(clause), _) => found.push(ClauseText {
                clause,
                start: token.span.start,
                end: token.span.end,
            }),
            (None, Some(last)) => last.end = token.span.end,
            (None, None) => {}
        }
    }
    found
}
