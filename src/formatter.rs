//! Canonical Liyana source printer.
//!
//! [`format_program`] prints an IR program with no access to the original
//! text (used for generated code). [`format_source`] is what `liyana fmt` uses:
//! it formats source text, re-emits `//` comments, keeps literal spellings,
//! and verifies the result before handing it back.

use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Write};

use serde_json::Value;

use crate::ast::{
    self, decode_internal_const, decode_internal_type_alias, supertrait_clause, Attribute,
    AttributeArg, AttributeValue, AttributeValueKind, BinOp, BoolLiteral, UnaryOp, Visibility,
};
use crate::contracts::old::old_value;
use crate::diagnostics::Diagnostic;
use crate::effects::order;
use crate::fn_effects;
use crate::ir;
use crate::ir_builder;
use crate::lexer::{self, Comment, Token, TokenKind};
use crate::loop_clauses::{condition, measure, DECREASES};
use crate::parser;
use crate::quantifiers::{quantifier, Domain};
use crate::span::Span;
use crate::type_names::written;

mod layout;
mod lists;

use layout::{GroupKind, Layout};
use lists::{Brackets, LastComma, ListItem};

const TUPLE_INTERNAL_NAME: &str = "Tuple";
/// Prefix of the temporary the parser introduces for `let (a, b) = expr;`.
/// `__` cannot start a user identifier, so the name is unambiguous.
const TUPLE_LET_TMP_PREFIX: &str = "__tuple_let_";
/// Type repr the IR builder uses for a typed hole (`_`).
const HOLE_TYPE_REPR: &str = "<?>";

/// Prints `program` in canonical form without source trivia.
///
/// Comments are not part of the IR, so use [`format_source`] when formatting
/// a file a person wrote.
pub fn format_program(program: &ir::Program) -> String {
    Printer::new(program, None).program(program)
}

/// Prints expressions as the clauses of a contract.
pub(crate) struct ContractPrinter(Printer<'static>);

impl ContractPrinter {
    /// A printer for the expressions of `program`.
    pub(crate) fn new(program: &ir::Program) -> Self {
        Self(Printer::new(program, None))
    }

    pub(crate) fn print(&mut self, condition: &ir::Expr) -> String {
        self.0.head(condition, 0, 0);
        self.take_line()
    }

    /// `result == value`
    pub(crate) fn print_result(&mut self, value: &ir::Expr) -> String {
        let (equal_prec, equal) = binop_info(BinOp::Eq);
        self.0.out.push_str(&format!("result {equal} "));
        self.0.head(value, equal_prec + 1, 0);
        self.take_line()
    }

    /// A clause in a message is on one line, however long it is.
    fn take_line(&mut self) -> String {
        self.0.layout = Layout::default();
        std::mem::take(&mut self.0.out)
    }
}

/// Why [`format_source`] could not produce formatted text.
#[derive(Debug)]
pub enum FormatError {
    /// The input has parse errors.
    Diagnostics(Vec<Diagnostic>),
    /// The formatted text did not pass self-verification (it did not parse,
    /// lost a comment, or changed the program). Nothing should be written.
    Verification(String),
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::Diagnostics(diagnostics) => {
                write!(
                    f,
                    "cannot format file with {} diagnostic(s)",
                    diagnostics.len()
                )
            }
            FormatError::Verification(reason) => {
                write!(f, "formatter self-check failed: {reason}")
            }
        }
    }
}

impl std::error::Error for FormatError {}

/// Formats Liyana source text, keeping every `//` comment.
///
/// Comments are re-emitted on their own lines before the item, statement,
/// field, variant, method, or match arm that follows them, or at the end of
/// the line they trailed. Single blank lines between those elements are kept.
/// Literals and the names of types keep their source spelling (`0xFF`, `\u{301}`, `Float`).
///
/// Before returning, the output is re-parsed and compared with the input:
/// the comment texts must be identical and the parsed program must be the
/// same up to spans and the documented canonicalizations. A mismatch is a
/// formatter bug and is reported as [`FormatError::Verification`].
pub fn format_source(source: &str, file: &str) -> Result<String, FormatError> {
    let (program, diagnostics) = parser::parse_as_written(source, file);
    if diagnostics.iter().any(Diagnostic::is_error) {
        // The errors are the ones of `liyana check`.
        let (_, diagnostics) = parser::parse(source, file);
        return Err(FormatError::Diagnostics(diagnostics));
    }
    let Some(program) = program else {
        return Err(FormatError::Diagnostics(diagnostics));
    };
    let ir = ir_builder::build_as_written(&program);
    let (tokens, comments, _) = lexer::lex_with_comments(source, file);
    let original_comments = comments.clone();
    let context = SourceContext::new(source, &tokens, comments, &program);
    let formatted = Printer::new(&ir, Some(context)).program(&ir);
    if formatted != source {
        verify_formatted(&program, source, &original_comments, &formatted, file)?;
    }
    Ok(formatted)
}

fn verify_formatted(
    original: &ast::Program,
    original_source: &str,
    original_comments: &[Comment],
    formatted: &str,
    file: &str,
) -> Result<(), FormatError> {
    let (program, diagnostics) = parser::parse_as_written(formatted, file);
    if let Some(diagnostic) = diagnostics.iter().find(|d| d.is_error()) {
        return Err(FormatError::Verification(format!(
            "formatted output does not parse ({}: {})",
            diagnostic.code, diagnostic.message
        )));
    }
    let Some(program) = program else {
        return Err(FormatError::Verification(
            "formatted output does not parse".to_string(),
        ));
    };

    let (_, comments, _) = lexer::lex_with_comments(formatted, file);
    let mut expected = original_comments
        .iter()
        .map(|c| c.text.as_str())
        .collect::<Vec<_>>();
    let mut actual = comments.iter().map(|c| c.text.as_str()).collect::<Vec<_>>();
    expected.sort_unstable();
    actual.sort_unstable();
    if expected != actual {
        return Err(FormatError::Verification(format!(
            "formatted output has {} comment(s) but the input has {}, or their text differs",
            actual.len(),
            expected.len()
        )));
    }

    let original_tokens = lexer::lex(original_source, file).0;
    let formatted_tokens = lexer::lex(formatted, file).0;
    let original_literals = literal_spellings(original_source, &original_tokens);
    let formatted_literals = literal_spellings(formatted, &formatted_tokens);
    if original_literals != formatted_literals {
        let position = original_literals
            .iter()
            .zip(&formatted_literals)
            .position(|(a, b)| a != b)
            .unwrap_or(original_literals.len().min(formatted_literals.len()));
        return Err(FormatError::Verification(format!(
            "formatted output changes literal #{} ({:?} -> {:?})",
            position + 1,
            original_literals.get(position).copied().unwrap_or("<none>"),
            formatted_literals
                .get(position)
                .copied()
                .unwrap_or("<none>")
        )));
    }

    let before = normalized_ast(original)?;
    let after = normalized_ast(&program)?;
    if let Some(path) = first_difference(&before, &after, "program") {
        return Err(FormatError::Verification(format!(
            "formatted output changes the program at `{path}`"
        )));
    }
    Ok(())
}

/// AST as JSON with spans removed and the formatter's canonicalizations
/// applied (sorted imports, sorted/deduplicated effects and capabilities).
fn normalized_ast(program: &ast::Program) -> Result<Value, FormatError> {
    let mut value = serde_json::to_value(program)
        .map_err(|err| FormatError::Verification(format!("cannot compare programs: {err}")))?;
    normalize_ast_value(&mut value);
    if let Some(Value::Array(imports)) = value.get_mut("imports") {
        imports.sort_by_key(|import| import.to_string());
    }
    Ok(value)
}

/// Source spelling of every numeric, string and char literal token, in
/// order. JSON comparison alone cannot see spelling (`0xFF` vs `255`) or
/// non-finite floats, which serialize as `null`.
fn literal_spellings<'a>(text: &'a str, tokens: &[Token]) -> Vec<&'a str> {
    tokens
        .iter()
        .filter(|token| {
            matches!(
                token.kind,
                TokenKind::Int(_) | TokenKind::Float(_) | TokenKind::String(_) | TokenKind::Char(_)
            )
        })
        .filter_map(|token| text.get(token.span.start..token.span.end))
        .collect()
}

fn normalize_ast_value(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(normalize_ast_value),
        Value::Object(map) => {
            let is_span = map.len() == 2 && map.contains_key("start") && map.contains_key("end");
            if is_span {
                *value = Value::Null;
                return;
            }
            for key in ["effects", "capabilities"] {
                if let Some(Value::Array(list)) = map.get_mut(key) {
                    list.sort_by_key(|item| item.to_string());
                    list.dedup();
                }
            }
            // `None()` is printed as `None`.
            if is_none_call_kind(map) {
                map.clear();
                map.insert("Var".to_string(), Value::String("None".to_string()));
                return;
            }
            map.values_mut().for_each(normalize_ast_value);
        }
        _ => {}
    }
}

/// An expression kind `{"Call": ...}` for `None()`: a call of `None`
/// without arguments.
fn is_none_call_kind(map: &serde_json::Map<String, Value>) -> bool {
    let Some(Value::Object(call)) = map.get("Call") else {
        return false;
    };
    let no_args = matches!(call.get("args"), Some(Value::Array(args)) if args.is_empty());
    let callee_is_none = call
        .get("callee")
        .and_then(|callee| callee.get("kind"))
        .and_then(|kind| kind.get("Var"))
        .is_some_and(|name| name == "None");
    map.len() == 1 && no_args && callee_is_none
}

fn first_difference(left: &Value, right: &Value, path: &str) -> Option<String> {
    match (left, right) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, value) in a {
                let child = format!("{path}.{key}");
                match b.get(key) {
                    Some(other) => {
                        if let Some(found) = first_difference(value, other, &child) {
                            return Some(found);
                        }
                    }
                    None => return Some(child),
                }
            }
            b.keys()
                .find(|key| !a.contains_key(*key))
                .map(|key| format!("{path}.{key}"))
        }
        (Value::Array(a), Value::Array(b)) => {
            for (idx, (x, y)) in a.iter().zip(b).enumerate() {
                if let Some(found) = first_difference(x, y, &format!("{path}[{idx}]")) {
                    return Some(found);
                }
            }
            (a.len() != b.len()).then(|| format!("{path}.len"))
        }
        _ => (left != right).then(|| path.to_string()),
    }
}

/// Original text, tokens and comments of the file being formatted.
struct SourceContext<'a> {
    text: &'a str,
    tokens: &'a [Token],
    comments: Vec<Comment>,
    /// Index of the first comment not yet printed. Comments after it may
    /// already be printed out of order (see [`Printer::hoist_interior`]).
    next_comment: usize,
    printed: Vec<bool>,
    /// Span of each literal token mapped to its index in `tokens`.
    literals: HashMap<(usize, usize), usize>,
    /// The brackets of the text, by the end of the closing one.
    brackets: HashMap<usize, Brackets>,
    module_span: Option<Span>,
    import_spans: Vec<Span>,
}

impl<'a> SourceContext<'a> {
    fn new(
        text: &'a str,
        tokens: &'a [Token],
        comments: Vec<Comment>,
        program: &ast::Program,
    ) -> Self {
        let literals = tokens
            .iter()
            .enumerate()
            .filter(|(_, token)| {
                matches!(
                    token.kind,
                    TokenKind::Int(_)
                        | TokenKind::Float(_)
                        | TokenKind::String(_)
                        | TokenKind::Template(_)
                        | TokenKind::Char(_)
                )
            })
            .map(|(idx, token)| ((token.span.start, token.span.end), idx))
            .collect();
        Self {
            text,
            tokens,
            brackets: lists::brackets(tokens, &comments),
            printed: vec![false; comments.len()],
            comments,
            next_comment: 0,
            literals,
            module_span: program.module.as_ref().map(|module| module.span),
            import_spans: program.imports.iter().map(|import| import.span).collect(),
        }
    }

    /// Index of the first comment that has not been printed yet.
    fn pending(&self) -> Option<usize> {
        (self.next_comment..self.comments.len()).find(|&idx| !self.printed[idx])
    }

    /// Marks comment `idx` as printed and moves the cursor past every
    /// printed comment.
    fn mark_printed(&mut self, idx: usize) {
        self.printed[idx] = true;
        while self.printed.get(self.next_comment) == Some(&true) {
            self.next_comment += 1;
        }
    }

    fn token_index_at_or_after(&self, pos: usize) -> usize {
        self.tokens.partition_point(|token| token.span.start < pos)
    }

    /// Source text of the literal token spanning exactly `span`, if `matches`
    /// accepts that token.
    fn literal_text(&self, span: Span, matches: impl Fn(&TokenKind) -> bool) -> Option<&'a str> {
        let idx = *self.literals.get(&(span.start, span.end))?;
        if !matches(&self.tokens[idx].kind) {
            return None;
        }
        self.text.get(span.start..span.end)
    }

    /// Start of the first `{` token at or after `pos`.
    fn open_brace_at_or_after(&self, pos: usize) -> Option<usize> {
        let idx = self.token_index_at_or_after(pos);
        self.tokens[idx..]
            .iter()
            .find(|token| matches!(token.kind, TokenKind::LBrace))
            .map(|token| token.span.start)
    }

    /// Start of the `}` matching the `{` that starts at `open`.
    fn matching_close_brace(&self, open: usize) -> Option<usize> {
        let idx = self.token_index_at_or_after(open);
        let mut depth = 0usize;
        for token in &self.tokens[idx..] {
            match token.kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(token.span.start);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Source spelling of a `self` receiver parameter (`self`, `&self`,
    /// `&mut self`, `self: Self`) with canonical spacing. The IR has one type
    /// for all of these and drops the borrow, so the source is the only record
    /// of how it was written.
    fn receiver_text(&self, span: Span) -> Option<String> {
        let start = self.token_index_at_or_after(span.start);
        let end = self
            .tokens
            .partition_point(|token| token.span.end <= span.end);
        let tokens = self.tokens.get(start..end)?;
        if !tokens
            .iter()
            .any(|token| matches!(&token.kind, TokenKind::Ident(name) if name == "self"))
        {
            return None;
        }
        let mut text = String::new();
        for token in tokens {
            text.push_str(self.text.get(token.span.start..token.span.end)?);
            if matches!(
                token.kind,
                TokenKind::KwMut | TokenKind::Colon | TokenKind::Comma
            ) {
                text.push(' ');
            }
        }
        Some(text)
    }

    /// The tokens of the tuple or struct pattern in `let PATTERN [: T] = ..` at `start`, and
    /// the names it binds in order.
    fn tuple_let_pattern(&self, start: usize) -> Option<(&'a [Token], Vec<String>)> {
        let idx = self.token_index_at_or_after(start);
        let tokens = self.tokens.get(idx..)?;
        if !matches!(tokens.first()?.kind, TokenKind::KwLet) {
            return None;
        }
        let mut names = Vec::new();
        let mut depth = 0usize;
        for (pos, token) in tokens.iter().enumerate().skip(1) {
            let next = tokens.get(pos + 1).map(|token| &token.kind);
            match &token.kind {
                TokenKind::LParen | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBrace => depth = depth.checked_sub(1)?,
                TokenKind::Comma | TokenKind::DotDot => {}
                TokenKind::ColonColon | TokenKind::Underscore => {}
                TokenKind::Colon if depth > 0 => {}
                TokenKind::Ident(name) => {
                    // Struct names, path segments and `field:` labels bind
                    // nothing; every other identifier is a binding.
                    let binds = !matches!(
                        next,
                        Some(TokenKind::LBrace | TokenKind::ColonColon | TokenKind::LParen)
                    ) && !(depth > 0 && matches!(next, Some(TokenKind::Colon)));
                    if binds {
                        names.push(name.clone());
                    }
                }
                TokenKind::Eq | TokenKind::Colon => {
                    return (pos > 1).then(|| (&tokens[1..pos], names));
                }
                _ => return None,
            }
        }
        None
    }
}

/// True when a whitespace-only line lies strictly between `from` and `to`.
fn has_blank_line(text: &str, from: usize, to: usize) -> bool {
    let Some(segment) = (from < to).then(|| text.get(from..to)).flatten() else {
        return false;
    };
    let lines = segment.split('\n').collect::<Vec<_>>();
    lines.len() >= 3
        && lines[1..lines.len() - 1]
            .iter()
            .any(|line| line.trim().is_empty())
}

fn visibility_prefix(visibility: Visibility) -> &'static str {
    match visibility {
        Visibility::Private => "",
        Visibility::Public => "pub ",
        Visibility::Crate => "pub(crate) ",
    }
}

fn stmt_span(stmt: &ir::Stmt) -> Span {
    match stmt {
        ir::Stmt::Let { span, .. }
        | ir::Stmt::Assign { span, .. }
        | ir::Stmt::Expr { span, .. }
        | ir::Stmt::Return { span, .. }
        | ir::Stmt::Assert { span, .. } => *span,
    }
}

/// Payload structs of struct-like enum variants (`Shape__Move`), by name.
fn struct_variant_payloads(program: &ir::Program) -> BTreeMap<String, ir::StructDef> {
    let structs = program
        .items
        .iter()
        .filter_map(|item| match item {
            ir::Item::Struct(s) => Some((s.name.clone(), s)),
            _ => None,
        })
        .collect::<BTreeMap<_, _>>();
    let mut out = BTreeMap::new();
    for item in &program.items {
        let ir::Item::Enum(e) = item else {
            continue;
        };
        for variant in &e.variants {
            let name = ast::struct_variant_payload_name(&e.name, &variant.name);
            if let Some(payload) = structs.get(&name) {
                out.insert(name, (*payload).clone());
            }
        }
    }
    out
}

/// The IR builder adds `Name::default()` for structs whose fields all have
/// defaults. It has no source syntax, so it is not printed.
fn is_synthesized_struct_default(f: &ir::Function, program: &ir::Program) -> bool {
    let Some(struct_name) = f.name.strip_suffix("::default") else {
        return false;
    };
    let body_is_empty_init = f.body.stmts.is_empty()
        && f.body.tail.as_ref().is_some_and(|tail| {
            matches!(&tail.kind, ir::ExprKind::StructInit { name, fields }
                if name == struct_name && fields.is_empty())
        });
    body_is_empty_init
        && program.items.iter().any(|item| {
            matches!(item, ir::Item::Struct(s)
                if s.name == struct_name
                    && s.span == f.span
                    && s.fields.iter().all(|field| field.default_value.is_some()))
        })
}

/// A desugared destructuring `let`: `let (a, b) = expr;` or
/// `let Point { x, y: (p, q), .. } = expr;`. The parser binds `expr` to a
/// temporary (`__tuple_let_N`, or `__struct_let_N__Point` for a struct
/// pattern, which nested struct patterns repeat) and projects each binding
/// from it.
struct TupleLetGroup<'s> {
    ty: Option<ir::TypeId>,
    expr: &'s ir::Expr,
    span: Span,
    /// The root of the pattern.
    root: DestructureNode,
    /// User bindings in order, with their path of field names from the root.
    bindings: Vec<(String, Vec<String>)>,
    /// Statements the group spans.
    statements: usize,
    /// Nested struct patterns: path from the root and struct name.
    nested: Vec<(Vec<String>, DestructureNode)>,
}

/// One level of a destructuring pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
enum DestructureNode {
    Tuple,
    Struct(String),
}

fn destructure_temp_kind(name: &str) -> Option<DestructureNode> {
    if name.starts_with(TUPLE_LET_TMP_PREFIX) {
        return Some(DestructureNode::Tuple);
    }
    let rest = name.strip_prefix(crate::parser::STRUCT_LET_TMP_PREFIX)?;
    let (_, struct_name) = rest.split_once("__")?;
    Some(DestructureNode::Struct(struct_name.to_string()))
}

fn tuple_let_group(stmts: &[ir::Stmt]) -> Option<TupleLetGroup<'_>> {
    let ir::Stmt::Let {
        name,
        mutable: false,
        ty,
        expr,
        span,
        ..
    } = stmts.first()?
    else {
        return None;
    };
    let root = destructure_temp_kind(name)?;
    // Temporaries of nested struct patterns, with their path from the root.
    let mut temps: Vec<(String, Vec<String>, DestructureNode)> =
        vec![(name.clone(), Vec::new(), root.clone())];
    let mut bindings = Vec::new();
    let mut statements = 1;
    for stmt in &stmts[1..] {
        let ir::Stmt::Let {
            name: binding,
            mutable: false,
            ty: None,
            expr: field_expr,
            ..
        } = stmt
        else {
            break;
        };
        let Some(path) = temps.iter().find_map(|(temp, prefix, _)| {
            named_field_path(field_expr, temp).map(|rest| {
                let mut full = prefix.clone();
                full.extend(rest);
                full
            })
        }) else {
            break;
        };
        statements += 1;
        match destructure_temp_kind(binding) {
            Some(DestructureNode::Struct(struct_name)) => {
                temps.push((binding.clone(), path, DestructureNode::Struct(struct_name)))
            }
            _ => bindings.push((binding.clone(), path)),
        }
    }
    Some(TupleLetGroup {
        ty: *ty,
        expr,
        span: *span,
        root,
        bindings,
        statements,
        nested: temps
            .into_iter()
            .skip(1)
            .map(|(_, path, node)| (path, node))
            .collect(),
    })
}

/// `tmp.a.0` → `["a", "0"]` when the chain is rooted at `tmp`.
fn named_field_path(expr: &ir::Expr, root: &str) -> Option<Vec<String>> {
    match &expr.kind {
        ir::ExprKind::Var(name) if name == root => Some(Vec::new()),
        ir::ExprKind::FieldAccess { base, field } => {
            let mut path = named_field_path(base, root)?;
            path.push(field.clone());
            Some(path)
        }
        _ => None,
    }
}

/// `tmp.0.1` → `[0, 1]` when the chain is rooted at `tmp`.
fn tuple_field_path(expr: &ir::Expr, root: &str) -> Option<Vec<usize>> {
    named_field_path(expr, root)?
        .iter()
        .map(|field| field.parse().ok())
        .collect()
}

/// Rebuilds a destructuring pattern from binding paths when the source is
/// not available. Missing tuple positions become `_`; struct patterns list
/// the bound fields and end with `..`.
fn render_destructure_pattern(group: &TupleLetGroup<'_>) -> String {
    render_destructure_node(&group.root, &group.bindings, &group.nested, &[])
}

fn render_destructure_node(
    node: &DestructureNode,
    bindings: &[(String, Vec<String>)],
    nested: &[(Vec<String>, DestructureNode)],
    prefix: &[String],
) -> String {
    let depth = prefix.len();
    // Child field names in first-use order.
    let mut fields: Vec<String> = Vec::new();
    let mut note = |field: &String| {
        if !fields.contains(field) {
            fields.push(field.clone());
        }
    };
    for (_, path) in bindings {
        if path.starts_with(prefix) && path.len() > depth {
            note(&path[depth]);
        }
    }
    for (path, _) in nested {
        if path.starts_with(prefix) && path.len() > depth {
            note(&path[depth]);
        }
    }
    let child = |field: &String| -> String {
        let mut path = prefix.to_vec();
        path.push(field.clone());
        if let Some((name, _)) = bindings.iter().find(|(_, p)| *p == path) {
            return name.clone();
        }
        let child_node = nested
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, node)| node.clone())
            .unwrap_or(DestructureNode::Tuple);
        render_destructure_node(&child_node, bindings, nested, &path)
    };
    match node {
        DestructureNode::Tuple => {
            let width = fields
                .iter()
                .filter_map(|field| field.parse::<usize>().ok())
                .map(|idx| idx + 1)
                .max()
                .unwrap_or(1);
            let parts = (0..width)
                .map(|idx| {
                    let field = idx.to_string();
                    if fields.contains(&field) {
                        child(&field)
                    } else {
                        "_".to_string()
                    }
                })
                .collect::<Vec<_>>();
            if parts.len() == 1 {
                format!("({},)", parts[0])
            } else {
                format!("({})", parts.join(", "))
            }
        }
        DestructureNode::Struct(name) => {
            let mut parts = fields
                .iter()
                .map(|field| {
                    let rendered = child(field);
                    if rendered == *field {
                        rendered
                    } else {
                        format!("{field}: {rendered}")
                    }
                })
                .collect::<Vec<_>>();
            parts.push("..".to_string());
            format!("{name} {{ {} }}", parts.join(", "))
        }
    }
}

pub(crate) fn format_type_repr(repr: &str) -> String {
    let repr = repr.trim();
    if repr == HOLE_TYPE_REPR {
        return "_".to_string();
    }
    // `Vec[Int]::Item`
    let last = repr.rsplit_once("::");
    if let Some((owner, name)) = last.filter(|(_, name)| !name.contains(']')) {
        return format!("{}::{name}", format_type_repr(owner));
    }
    let Some(args) = extract_generic_args(repr) else {
        return repr.to_string();
    };
    let base = base_type_name(repr);
    // `Fn[A, B, R]` is written `Fn(A, B) -> R`.
    if let ("Fn", Some((ret, params))) = (base, args.split_last()) {
        let params: Vec<_> = params.iter().map(|it| format_type_repr(it)).collect();
        let (result, effects) = fn_effects::split_result(ret);
        let clause = match effects.is_empty() {
            true => String::new(),
            false => format!(" effects {{ {} }}", written_effects(&effects)),
        };
        let result = format_return_type_repr(result);
        return format!("Fn({}) -> {result}{clause}", params.join(", "));
    }
    let rendered = args
        .iter()
        .map(|arg| format_type_repr(arg))
        .collect::<Vec<_>>();
    if base == TUPLE_INTERNAL_NAME {
        if rendered.len() == 1 {
            format!("({},)", rendered[0])
        } else {
            format!("({})", rendered.join(", "))
        }
    } else {
        format!("{base}[{}]", rendered.join(", "))
    }
}

/// A type after the `->` of a function. A clause after it belongs to that function,
/// so a function type with a clause of its own needs parentheses.
pub(crate) fn format_return_type_repr(repr: &str) -> String {
    let text = format_type_repr(repr);
    let is_function = base_type_name(repr.trim()) == "Fn";
    match is_function && text.ends_with('}') {
        true => format!("({text})"),
        false => text,
    }
}

/// `effects` in the order of a clause, as the program writes them.
fn written_effects(effects: &[&str]) -> String {
    let mut effects = effects.to_vec();
    effects.sort_by(|a, b| order(a, b));
    effects.dedup();
    let names: Vec<_> = effects.into_iter().map(written).collect();
    names.join(", ")
}

fn base_type_name(ty: &str) -> &str {
    ty.split_once('[').map(|(base, _)| base).unwrap_or(ty)
}

fn extract_generic_args(ty: &str) -> Option<Vec<String>> {
    let start = ty.find('[')?;
    if !ty.ends_with(']') || start + 1 >= ty.len() {
        return None;
    }
    let inner = &ty[start + 1..ty.len() - 1];
    Some(split_top_level(inner))
}

fn split_top_level(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0_i32;
    let mut start = 0;
    for (idx, ch) in input.char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => depth -= 1,
            ',' if depth == 0 => {
                out.push(input[start..idx].trim().to_string());
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = input[start..].trim();
    if !tail.is_empty() {
        out.push(tail.to_string());
    }
    out
}

fn format_attributes_inline(attrs: &[Attribute], source: Option<&SourceContext>) -> String {
    attrs
        .iter()
        .map(|attr| format_single_attribute(attr, source))
        .collect::<Vec<_>>()
        .join(" ")
        + " "
}

fn format_single_attribute(attr: &Attribute, source: Option<&SourceContext>) -> String {
    let mut out = String::new();
    out.push_str("#[");
    out.push_str(&attr.name);
    if !attr.args.is_empty() {
        out.push('(');
        out.push_str(
            &attr
                .args
                .iter()
                .map(|arg| match arg {
                    AttributeArg::Positional(value) => format_attribute_value(value, source),
                    AttributeArg::Named { name, value, .. } => {
                        format!("{name} = {}", format_attribute_value(value, source))
                    }
                })
                .collect::<Vec<_>>()
                .join(", "),
        );
        out.push(')');
    }
    out.push(']');
    out
}

/// Literal values keep their source spelling (`0xFF`, `"\u{301}"`).
fn format_attribute_value(value: &AttributeValue, source: Option<&SourceContext>) -> String {
    let literal = source.and_then(|source| {
        source.literal_text(value.span, |kind| {
            matches!(
                (&value.kind, kind),
                (AttributeValueKind::Int(_), TokenKind::Int(_))
                    | (AttributeValueKind::String(_), TokenKind::String(_))
            )
        })
    });
    if let Some(text) = literal {
        return text.to_string();
    }
    match &value.kind {
        AttributeValueKind::String(text) => format!("\"{}\"", escape_aic_string_literal(text)),
        AttributeValueKind::Int(number) => number.to_string(),
        AttributeValueKind::Bool(BoolLiteral::True) => "true".to_string(),
        AttributeValueKind::Bool(BoolLiteral::False) => "false".to_string(),
        AttributeValueKind::Ident(name) => name.clone(),
    }
}

fn sorted_unique(items: &[String]) -> Vec<String> {
    let mut items = items.to_vec();
    items.sort_by(|a, b| order(a, b));
    items.dedup();
    items.iter().map(|it| written(it).into_owned()).collect()
}

struct Printer<'a> {
    out: String,
    /// Where the lines of `out` can end.
    layout: Layout,
    type_map: BTreeMap<ir::TypeId, String>,
    source: Option<SourceContext<'a>>,
    /// Index expressions of place assignments (`v[i] = x`), which the IR
    /// builder binds to hidden `let`s; printed back inside the brackets.
    place_indexes: BTreeMap<String, ir::Expr>,
    /// Hidden payload structs of struct-like enum variants, by name; they
    /// are printed inside their enum, not as items.
    payload_structs: BTreeMap<String, ir::StructDef>,
    /// Set at the top level of a head (a condition, scrutinee or contract):
    /// a `{` after it starts a block, so struct literals, blocks and closures
    /// are printed in parentheses there. Brackets and blocks clear it.
    in_head: bool,
    /// What the next expression is a part of.
    chain: Chain,
}

/// The chain whose first part is an expression. Its lines can end before each other part.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Chain {
    #[default]
    None,
    /// Operators with this precedence.
    Operators(u8),
    /// Calls of methods.
    Calls,
}

impl<'a> Printer<'a> {
    fn new(program: &ir::Program, source: Option<SourceContext<'a>>) -> Self {
        Self {
            out: String::new(),
            layout: Layout::default(),
            type_map: type_map(program),
            source,
            place_indexes: BTreeMap::new(),
            payload_structs: struct_variant_payloads(program),
            in_head: false,
            chain: Chain::None,
        }
    }

    fn program(mut self, program: &ir::Program) -> String {
        if let Some(module) = &program.module {
            let span = self.source.as_ref().and_then(|source| source.module_span);
            if let Some(span) = span {
                self.leading(span.start, span.end, 0, None);
            }
            self.out.push_str("module ");
            self.out.push_str(&module.join("."));
            self.out.push(';');
            if let Some(span) = span {
                self.trailing(span.end);
            }
            self.out.push_str("\n\n");
        }

        self.imports(program);

        let mut first = true;
        let mut last_end = None;
        for item in &program.items {
            if let ir::Item::Function(f) = item {
                if is_synthesized_struct_default(f, program)
                    || ir_builder::is_generated_try_new(f, program)
                {
                    continue;
                }
            }
            if let ir::Item::Struct(s) = item {
                if self.payload_structs.contains_key(&s.name) {
                    continue;
                }
            }
            if !first {
                self.out.push('\n');
            }
            first = false;
            last_end = Some(match item {
                ir::Item::Function(f) => {
                    self.function(f);
                    f.span.end
                }
                ir::Item::Struct(s) => {
                    self.struct_def(s);
                    s.span.end
                }
                ir::Item::Enum(e) => {
                    self.enum_def(e);
                    e.span.end
                }
                ir::Item::Trait(t) => {
                    self.trait_def(t);
                    t.span.end
                }
                ir::Item::Impl(i) => {
                    self.impl_def(i);
                    i.span.end
                }
                ir::Item::Effect(e) => {
                    self.effect_def(e);
                    e.span.end
                }
            });
        }

        self.comments_before(usize::MAX, 0, last_end);
        self.layout.finish(&self.out)
    }

    fn imports(&mut self, program: &ir::Program) {
        if program.imports.is_empty() {
            return;
        }
        let spans = self
            .source
            .as_ref()
            .map(|source| source.import_spans.clone())
            .filter(|spans| spans.len() == program.imports.len());
        // Each import is printed with its own comments, then the chunks are
        // sorted so comments travel with the import they describe.
        let mut chunks = Vec::with_capacity(program.imports.len());
        for (idx, import) in program.imports.iter().enumerate() {
            let saved = std::mem::take(&mut self.out);
            // An import has no place where its line can end.
            let layout = std::mem::take(&mut self.layout);
            let span = spans.as_ref().map(|spans| spans[idx]);
            if let Some(span) = span {
                self.leading(span.start, span.end, 0, None);
            }
            self.out.push_str("import ");
            self.out.push_str(&import.join("."));
            self.out.push(';');
            if let Some(span) = span {
                self.trailing(span.end);
            }
            self.out.push('\n');
            chunks.push((import, std::mem::replace(&mut self.out, saved)));
            self.layout = layout;
        }
        chunks.sort_by(|a, b| a.0.cmp(b.0));
        for (_, chunk) in chunks {
            self.out.push_str(&chunk);
        }
        self.out.push('\n');
    }

    // ---- trivia -------------------------------------------------------

    fn push_indent(&mut self, indent: usize) {
        self.out.push_str(&" ".repeat(indent));
    }

    /// Ends the output with exactly one empty line, unless it already does or
    /// a block was just opened.
    fn blank_line(&mut self) {
        if self.out.ends_with('\n') && !self.out.ends_with("\n\n") && !self.out.ends_with("{\n") {
            self.out.push('\n');
        }
    }

    /// Emits every pending comment that starts before `anchor`, one per line
    /// at `indent`. Blank lines between consecutive elements are kept.
    /// Returns the end of the last emitted comment, or `prev_end`.
    fn comments_before(
        &mut self,
        anchor: usize,
        indent: usize,
        prev_end: Option<usize>,
    ) -> Option<usize> {
        let mut last = prev_end;
        loop {
            let Some(source) = self.source.as_mut() else {
                return last;
            };
            let Some(idx) = source.pending() else {
                return last;
            };
            let comment = &source.comments[idx];
            if comment.span.start >= anchor {
                return last;
            }
            let blank = last.is_some_and(|end| {
                // Only the whitespace directly before the comment counts:
                // `end` can lie before code that is printed elsewhere.
                let trivia_start = source.text[..comment.span.start].trim_end().len().max(end);
                has_blank_line(source.text, trivia_start, comment.span.start)
            });
            let text = comment.text.clone();
            let end = comment.span.end;
            source.mark_printed(idx);

            if !self.out.is_empty() && !self.out.ends_with('\n') {
                self.out.push('\n');
            }
            if blank {
                self.blank_line();
            }
            self.push_indent(indent);
            self.layout.comment(self.out.len());
            self.out.push_str(&text);
            self.out.push('\n');
            last = Some(end);
        }
    }

    /// Comments before the element starting at `start`, then a blank line if
    /// the source had one between them (or between the previous element and
    /// this one). Comments up to `anchor` (at or after `start`) are emitted
    /// too: they sit inside the element at a spot the canonical layout puts
    /// on the element's first line, so they move above it.
    fn leading(&mut self, start: usize, anchor: usize, indent: usize, prev_end: Option<usize>) {
        let last = self.comments_before(anchor.max(start), indent, prev_end);
        let blank = match (&self.source, last) {
            (Some(source), Some(end)) if end <= start => has_blank_line(source.text, end, start),
            _ => false,
        };
        if blank {
            self.blank_line();
        }
    }

    /// Comments before the element spanning `span`, then the comments
    /// inside it that lie outside every nested region in `regions` (blocks
    /// and `match` bodies print their own comments). The canonical layout
    /// prints those parts of the element inline, so their comments move
    /// above it.
    fn leading_hoisted(
        &mut self,
        span: Span,
        regions: &[(usize, usize)],
        indent: usize,
        prev_end: Option<usize>,
    ) {
        self.leading(span.start, span.start, indent, prev_end);
        self.hoist(span, regions, indent);
    }

    /// The comments inside `span` that lie outside of `regions`, one per line.
    fn hoist(&mut self, span: Span, regions: &[(usize, usize)], indent: usize) {
        let Some(source) = self.source.as_mut() else {
            return;
        };
        let mut hoisted = Vec::new();
        for idx in source.next_comment..source.comments.len() {
            let start = source.comments[idx].span.start;
            if start >= span.end {
                break;
            }
            let in_region = regions
                .iter()
                .any(|&(from, to)| from <= start && start < to);
            if !source.printed[idx] && start >= span.start && !in_region {
                hoisted.push(idx);
            }
        }
        let texts = hoisted
            .into_iter()
            .map(|idx| {
                source.mark_printed(idx);
                source.comments[idx].text.clone()
            })
            .collect::<Vec<_>>();
        for text in texts {
            self.push_indent(indent);
            self.layout.comment(self.out.len());
            self.out.push_str(&text);
            self.out.push('\n');
        }
    }

    /// Appends ` // ...` when the next comment follows `end` on the same
    /// source line with only `,`/`;` in between.
    fn trailing(&mut self, end: usize) {
        let Some(source) = self.source.as_mut() else {
            return;
        };
        let Some(idx) = source.pending() else {
            return;
        };
        let comment = &source.comments[idx];
        let Some(between) = source.text.get(end..comment.span.start) else {
            return;
        };
        if !between
            .chars()
            .all(|ch| matches!(ch, ' ' | '\t' | ',' | ';'))
        {
            return;
        }
        self.layout.comment(self.out.len());
        self.out.push(' ');
        self.out.push_str(&comment.text);
        source.mark_printed(idx);
    }

    /// Trailing comment on the line of the `{` that starts at `open`.
    fn trailing_after_open_brace(&mut self, open: Option<usize>) {
        let Some(open) = open else {
            return;
        };
        let is_brace = self
            .source
            .as_ref()
            .is_some_and(|source| source.text.as_bytes().get(open) == Some(&b'{'));
        if is_brace {
            self.trailing(open + 1);
        }
    }

    /// End of the token starting at or after `pos` when `matches` accepts
    /// it; `pos` otherwise.
    fn end_of_token_at(&self, pos: usize, matches: impl Fn(&TokenKind) -> bool) -> usize {
        self.source
            .as_ref()
            .and_then(|source| source.tokens.get(source.token_index_at_or_after(pos)))
            .filter(|token| matches(&token.kind))
            .map_or(pos, |token| token.span.end)
    }

    /// True when a pending comment lies between the `{` at `open` and its
    /// matching `}`.
    fn has_comments_inside(&self, open: Option<usize>) -> bool {
        let Some(source) = self.source.as_ref() else {
            return false;
        };
        let Some(close) = open.and_then(|open| source.matching_close_brace(open)) else {
            return false;
        };
        source
            .pending()
            .is_some_and(|idx| source.comments[idx].span.start < close)
    }

    fn open_brace_after(&self, pos: usize) -> Option<usize> {
        self.source.as_ref()?.open_brace_at_or_after(pos)
    }

    fn close_brace_for(&self, open: Option<usize>) -> Option<usize> {
        self.source.as_ref()?.matching_close_brace(open?)
    }

    /// Prints attributes one per line with their comments, then the comments
    /// between the last attribute and the element with the span `header`,
    /// and those inside of `header` but outside of `regions` (see
    /// [`Printer::leading_hoisted`]).
    fn attributes(
        &mut self,
        attrs: &[Attribute],
        header: Span,
        regions: &[(usize, usize)],
        indent: usize,
        prev_end: Option<usize>,
    ) {
        let mut prev = prev_end;
        for attr in attrs {
            self.leading(attr.span.start, attr.span.start, indent, prev);
            self.push_indent(indent);
            self.out
                .push_str(&format_single_attribute(attr, self.source.as_ref()));
            self.trailing(attr.span.end);
            self.out.push('\n');
            prev = Some(attr.span.end);
        }
        let anchor = match attrs.last() {
            Some(last) => self
                .source
                .as_ref()
                .and_then(|source| {
                    source
                        .tokens
                        .get(source.token_index_at_or_after(last.span.end))
                        .map(|token| token.span.start)
                })
                .unwrap_or(header.start),
            None => header.start,
        };
        let header = Span::new(anchor, header.end.max(anchor));
        self.leading_hoisted(header, regions, indent, prev);
    }

    /// The parts of the head of a function, or of the value of a constant, that print their
    /// own comments.
    fn header_regions(&self, f: &ir::Function) -> Vec<(usize, usize)> {
        let source = self.source.as_ref();
        let last = f.params.last().map(|param| param.span.end);
        let mut regions = Vec::new();
        regions.extend(last.and_then(|end| source?.list_with_comments(end)));
        let clauses = f.requires.iter().chain(&f.ensures);
        let measure = measure(&f.body).map(|it| it.value);
        let is_const = f.is_const || decode_internal_const(&f.name).is_some();
        let value = f.body.tail.as_deref().filter(|_| is_const);
        for expr in clauses.chain(measure).chain(value) {
            nested_regions(expr, source, &mut regions);
        }
        regions
    }

    // ---- items ----------------------------------------------------------

    fn display_type(&self, ty: &ir::TypeId) -> String {
        self.type_map
            .get(ty)
            .map(|repr| format_type_repr(repr))
            .unwrap_or_else(|| "_".to_string())
    }

    fn generic_params(&self, generics: &[ir::GenericParam]) -> String {
        self.function_generics(generics, &[])
    }

    /// The type parameters of a function, and its effect variables after them.
    fn function_generics(&self, generics: &[ir::GenericParam], effects: &[String]) -> String {
        if generics.is_empty() && effects.is_empty() {
            return String::new();
        }
        let display = |ty: &ir::TypeId| self.display_type(ty);
        let types = generics
            .iter()
            .map(|it| ast::type_parameter_text(&it.name, &it.bounds, &it.items, &display));
        let effects = effects.iter().map(|it| format!("effect {}", written(it)));
        let params: Vec<_> = types.chain(effects).collect();
        format!("[{}]", params.join(", "))
    }

    /// ` where I::Item: Show`
    fn where_clause(&mut self, generics: &[ir::GenericParam]) {
        let items = generics.iter().flat_map(|it| &it.items);
        let clause = ast::where_clause(items, &|ty| self.display_type(ty));
        if clause.starts_with(' ') {
            self.layout.line_break(self.out.len(), 1);
        }
        self.out.push_str(&clause);
    }

    /// The associated types of a trait or an `impl`, before its other members.
    fn associated_types(
        &mut self,
        types: &[ast::AssociatedType<ir::TypeId>],
        prev: &mut Option<usize>,
    ) {
        for def in types {
            self.attributes(&def.attrs, def.span, &[], 4, *prev);
            self.out.push_str("    ");
            let text = ast::associated_type_text(def, &|ty| self.display_type(ty));
            self.out.push_str(&text);
            self.trailing(def.span.end);
            self.out.push('\n');
            *prev = Some(def.span.end);
        }
    }

    fn display_return_type(&self, ty: &ir::TypeId) -> String {
        let repr = self.type_map.get(ty);
        repr.map_or_else(|| "_".to_string(), |repr| format_return_type_repr(repr))
    }

    fn params(&mut self, params: &[ir::Param], indent: usize) {
        let params = params.iter().map(|p| {
            let attrs = if p.attrs.is_empty() {
                String::new()
            } else {
                format_attributes_inline(&p.attrs, self.source.as_ref())
            };
            let receiver = (p.name == "self")
                .then(|| self.source.as_ref()?.receiver_text(p.span))
                .flatten();
            let text = match receiver {
                Some(receiver) => format!("{attrs}{receiver}"),
                // Without source text, `self: Type` would take the
                // receiver by value, so `&mut self` keeps its spelling.
                None if p.mutable_receiver => format!("{attrs}&mut self"),
                None => format!("{attrs}{}: {}", p.name, self.display_type(&p.ty)),
            };
            ListItem::Text(text, Some(p.span))
        });
        let params: Vec<_> = params.collect();
        self.list(("(", ")"), &params, LastComma::OnLines, indent);
    }

    /// Starts a clause of a head with ` word `. The line can end before it.
    fn clause(&mut self, word: &str) {
        self.layout.line_break(self.out.len(), 1);
        self.out.push_str(&format!(" {word} "));
    }

    fn effects_and_capabilities(&mut self, f: &ir::Function) {
        let clauses = [("effects", &f.effects), ("capabilities", &f.capabilities)];
        for (word, names) in clauses.into_iter().filter(|(_, names)| !names.is_empty()) {
            self.clause(word);
            let names = sorted_unique(names).join(", ");
            self.out.push_str(&format!("{{ {names} }}"));
        }
    }

    fn function(&mut self, f: &ir::Function) {
        let is_item = f.is_extern
            || f.is_intrinsic
            || decode_internal_type_alias(&f.name).is_some()
            || decode_internal_const(&f.name).is_some();
        let header_end = if is_item {
            f.span.end
        } else {
            f.body.span.start
        };
        let header = Span::new(f.span.start, header_end);
        self.attributes(&f.attrs, header, &self.header_regions(f), 0, None);
        if let Some(name) = decode_internal_type_alias(&f.name) {
            self.out.push_str("type ");
            self.out.push_str(name);
            self.out.push_str(&self.generic_params(&f.generics));
            self.out.push_str(" = ");
            self.out.push_str(&self.display_type(&f.ret_type));
            self.out.push(';');
            self.trailing(f.span.end);
            self.out.push('\n');
            return;
        }
        if let Some(name) = decode_internal_const(&f.name) {
            self.constant(f, name, 0);
            self.trailing(f.span.end);
            self.out.push('\n');
            return;
        }

        self.out.push_str(visibility_prefix(f.visibility));
        if f.is_extern {
            self.out.push_str("extern \"");
            self.out.push_str(f.extern_abi.as_deref().unwrap_or("C"));
            self.out.push_str("\" fn ");
            self.out.push_str(&f.name);
            self.out
                .push_str(&self.function_generics(&f.generics, &f.effect_variables));
            self.params(&f.params, 0);
            self.out.push_str(" -> ");
            self.out.push_str(&self.display_return_type(&f.ret_type));
            // Every extern declares its effects, so an empty set prints as
            // `effects { }` (a declared pure C function), never as nothing.
            let effects = match f.effects.is_empty() {
                true => " effects { }".to_string(),
                false => format!(" effects {{ {} }}", sorted_unique(&f.effects).join(", ")),
            };
            self.out.push_str(&effects);
            self.layout.open(self.out.len(), GroupKind::Chain, 0);
            self.written_contract(f, 0);
            self.layout.close(self.out.len());
            self.out.push(';');
            self.trailing(f.span.end);
            self.out.push('\n');
            return;
        }

        if f.is_intrinsic {
            self.out.push_str("intrinsic fn ");
            self.out.push_str(&f.name);
            self.out
                .push_str(&self.function_generics(&f.generics, &f.effect_variables));
            self.params(&f.params, 0);
            self.out.push_str(" -> ");
            self.out.push_str(&self.display_return_type(&f.ret_type));
            self.layout.open(self.out.len(), GroupKind::Chain, 0);
            self.effects_and_capabilities(f);
            self.written_contract(f, 0);
            self.layout.close(self.out.len());
            self.out.push(';');
            self.trailing(f.span.end);
            self.out.push('\n');
            return;
        }

        self.signature(f, &f.name, &f.generics, true, 0);
        self.block(&f.body, 0);
        self.trailing(f.body.span.end);
        self.out.push('\n');
    }

    /// `const name: Type = value;`. A trait can leave the value to each `impl`.
    fn constant(&mut self, f: &ir::Function, name: &str, indent: usize) {
        self.out.push_str("const ");
        self.out.push_str(name);
        self.out.push_str(": ");
        self.out.push_str(&self.display_type(&f.ret_type));
        if let Some(value) = &f.body.tail {
            self.out.push_str(" = ");
            self.expr(value, 0, indent);
        }
        self.out.push(';');
    }

    /// `[total ][async ][unsafe ]fn name[generics](params) -> ret` plus
    /// effects, capabilities and contracts, and the space before a body.
    fn signature(
        &mut self,
        f: &ir::Function,
        name: &str,
        generics: &[ir::GenericParam],
        has_body: bool,
        indent: usize,
    ) {
        if f.is_total {
            self.out.push_str("total ");
        }
        if f.is_async {
            self.out.push_str("async ");
        }
        if f.is_unsafe {
            self.out.push_str("unsafe ");
        }
        self.out.push_str("fn ");
        self.out.push_str(name);
        self.out
            .push_str(&self.function_generics(generics, &f.effect_variables));
        self.params(&f.params, indent);
        self.out.push_str(" -> ");
        self.out.push_str(&self.display_return_type(&f.ret_type));
        let end = self.out.len();
        self.layout.open(end, GroupKind::Chain, indent);
        self.where_clause(generics);
        self.effects_and_capabilities(f);
        self.written_contract(f, indent);
        self.contract_clauses(measure_clause(&f.body), indent);
        self.end_clauses(end, has_body);
    }

    /// Repeated clauses were folded into one `&&` chain by the parser;
    /// print them as the clauses the source wrote (#504).
    fn written_contract(&mut self, f: &ir::Function, indent: usize) {
        let requires = f.requires_clauses().into_iter().map(|it| ("requires", it));
        let ensures = f.ensures_clauses().into_iter().map(|it| ("ensures", it));
        self.contract_clauses(requires.chain(ensures), indent);
    }

    /// Ends the group of clauses that started at `start`, with the space before a body.
    fn end_clauses(&mut self, start: usize, has_body: bool) {
        if has_body {
            if self.out.len() > start {
                self.layout.last_break(self.out.len(), 1, "");
            }
            self.out.push(' ');
        }
        self.layout.close(self.out.len());
    }

    fn contract_clauses<'e>(
        &mut self,
        clauses: impl IntoIterator<Item = (&'static str, &'e ir::Expr)>,
        indent: usize,
    ) {
        for (word, expr) in clauses {
            self.clause(word);
            self.head(expr, 0, indent);
        }
    }

    fn method_name(method: &ir::Function) -> &str {
        method
            .name
            .rsplit("::")
            .next()
            .unwrap_or(method.name.as_str())
    }

    fn struct_def(&mut self, s: &ir::StructDef) {
        if s.shape != ast::StructShape::Named {
            // `struct S;` / `struct S(Int, pub Bool);` / `newtype S = Int;` /
            // `type S = Int where self > 0;`
            let source = self.source.as_ref();
            let last = s.fields.last().map(|field| field.span.end);
            let list = last.and_then(|end| source?.list_with_comments(end));
            let mut regions = Vec::from_iter(list);
            if let Some(condition) = &s.invariant {
                nested_regions(condition, source, &mut regions);
            }
            self.attributes(&s.attrs, s.span, &regions, 0, None);
            // The visibility of a refinement type is the one of an alias.
            let is_refined = s.shape == ast::StructShape::Refined;
            let visibility = |it| {
                if is_refined {
                    ""
                } else {
                    visibility_prefix(it)
                }
            };
            self.out.push_str(visibility(s.visibility));
            self.out.push_str(s.shape.keyword());
            self.out.push(' ');
            self.out.push_str(&s.name);
            self.out.push_str(&self.generic_params(&s.generics));
            let fields = s.fields.iter().map(|field| {
                let visibility = visibility(field.visibility);
                let text = format!("{visibility}{}", self.display_type(&field.ty));
                ListItem::Text(text, Some(field.span))
            });
            let fields: Vec<_> = fields.collect();
            match (s.shape, &fields[..]) {
                (
                    ast::StructShape::Newtype | ast::StructShape::Refined,
                    [ListItem::Text(it, _)],
                ) => self.out.push_str(&format!(" = {it}")),
                (ast::StructShape::Tuple, _) => {
                    self.list(("(", ")"), &fields, LastComma::OnLines, 0);
                }
                _ => {}
            }
            self.where_clause(&s.generics);
            if let Some(inv) = &s.invariant {
                let keyword = s.shape.condition_keyword();
                self.out.push_str(&format!(" {keyword} "));
                self.expr(inv, 0, 0);
            }
            self.out.push(';');
            self.trailing(s.span.end);
            self.out.push('\n');
            return;
        }
        let open = self.open_brace_after(s.span.start);
        let header = Span::new(s.span.start, open.unwrap_or(s.span.start));
        self.attributes(&s.attrs, header, &[], 0, None);
        self.out.push_str(visibility_prefix(s.visibility));
        self.out.push_str("struct ");
        self.out.push_str(&s.name);
        self.out.push_str(&self.generic_params(&s.generics));
        self.where_clause(&s.generics);
        self.out.push_str(" {");
        self.trailing_after_open_brace(open);
        self.out.push('\n');
        let mut prev = None;
        for field in &s.fields {
            let mut regions = Vec::new();
            if let Some(value) = &field.default_value {
                nested_regions(value, self.source.as_ref(), &mut regions);
            }
            self.attributes(&field.attrs, field.span, &regions, 4, prev);
            self.out.push_str("    ");
            self.out.push_str(visibility_prefix(field.visibility));
            self.out.push_str(&field.name);
            self.out.push_str(": ");
            self.out.push_str(&self.display_type(&field.ty));
            if let Some(default) = &field.default_value {
                self.out.push_str(" = ");
                self.expr(default, 0, 4);
            }
            self.out.push(',');
            self.trailing(field.span.end);
            self.out.push('\n');
            prev = Some(field.span.end);
        }
        let close = self.close_brace_for(open);
        self.comments_before(close.unwrap_or(s.span.end), 4, prev);
        self.out.push('}');
        if let Some(inv) = &s.invariant {
            self.out.push_str(" invariant ");
            self.head(inv, 0, 0);
        }
        self.trailing(s.span.end);
        self.out.push('\n');
    }

    fn enum_def(&mut self, e: &ir::EnumDef) {
        let open = self.open_brace_after(e.span.start);
        let header = Span::new(e.span.start, open.unwrap_or(e.span.start));
        self.attributes(&e.attrs, header, &[], 0, None);
        self.out.push_str(visibility_prefix(e.visibility));
        self.out.push_str("enum ");
        self.out.push_str(&e.name);
        self.out.push_str(&self.generic_params(&e.generics));
        self.where_clause(&e.generics);
        self.out.push_str(" {");
        self.trailing_after_open_brace(open);
        self.out.push('\n');
        let mut prev = None;
        for variant in &e.variants {
            let payload = variant.payload.map(|ty| self.payload(&ty, variant.span));
            let source = self.source.as_ref();
            let list = payload.as_ref().and_then(|payload| {
                let end = payload.items.last()?.span()?.end;
                source?.list_with_comments(end)
            });
            let regions = Vec::from_iter(list);
            self.attributes(&variant.attrs, variant.span, &regions, 4, prev);
            self.out.push_str("    ");
            self.out.push_str(&variant.name);
            let delimited = payload.as_ref().is_some_and(|it| it.is_delimited);
            if let Some(Payload {
                brackets, items, ..
            }) = payload
            {
                self.list(brackets, &items, LastComma::OnLines, 4);
            }
            self.out.push(',');
            // A single payload's span stops at its type, before the `)`.
            let end = match variant.payload {
                Some(_) if !delimited => {
                    self.end_of_token_at(variant.span.end, |kind| matches!(kind, TokenKind::RParen))
                }
                _ => variant.span.end,
            };
            self.trailing(end);
            self.out.push('\n');
            prev = Some(end);
        }
        let close = self.close_brace_for(open);
        self.comments_before(close.unwrap_or(e.span.end), 4, prev);
        self.out.push('}');
        self.trailing(e.span.end);
        self.out.push('\n');
    }

    /// What is behind the name of the variant with the span `variant`.
    fn payload(&self, ty: &ir::TypeId, variant: Span) -> Payload {
        let repr = self.type_map.get(ty).cloned().unwrap_or_default();
        let base = repr.split('[').next().unwrap_or("");
        if let Some(payload) = self.payload_structs.get(base) {
            let fields = payload.fields.iter().map(|field| {
                let attrs = match field.attrs.is_empty() {
                    true => String::new(),
                    false => format_attributes_inline(&field.attrs, self.source.as_ref()),
                };
                let text = format!("{attrs}{}: {}", field.name, self.display_type(&field.ty));
                ListItem::Text(text, Some(field.span))
            });
            return Payload {
                brackets: (" { ", "}"),
                items: fields.collect(),
                is_delimited: true,
            };
        }
        let types = extract_generic_args(&repr).filter(|_| base == TUPLE_INTERNAL_NAME);
        let types = types.filter(|types| types.len() > 1);
        let is_delimited = types.is_some();
        // The IR has no spans for the types. The last one is before the `)`.
        let end = match is_delimited {
            true => variant.end.saturating_sub(1),
            false => variant.end,
        };
        let types = match types {
            Some(types) => types.iter().map(|it| format_type_repr(it)).collect(),
            None => vec![self.display_type(ty)],
        };
        let is_single = types.len() == 1;
        let items = types.into_iter().map(|text| {
            let start = if is_single { variant.start } else { end };
            ListItem::Text(text, Some(Span::new(start, end)))
        });
        Payload {
            brackets: ("(", ")"),
            items: items.collect(),
            is_delimited,
        }
    }

    fn effect_def(&mut self, e: &ir::EffectDef) {
        self.attributes(&[], e.span, &[], 0, None);
        self.out.push_str(visibility_prefix(e.visibility));
        self.out.push_str(&format!("effect {};", e.name));
        self.trailing(e.span.end);
        self.out.push('\n');
    }

    fn trait_def(&mut self, t: &ir::TraitDef) {
        let open = self
            .open_brace_after(t.span.start)
            .filter(|open| *open < t.span.end);
        let header = Span::new(t.span.start, open.unwrap_or(t.span.end));
        self.attributes(&t.attrs, header, &[], 0, None);
        self.out.push_str(visibility_prefix(t.visibility));
        self.out.push_str("trait ");
        self.out.push_str(&t.name);
        self.out.push_str(&self.generic_params(&t.generics));
        let supertraits = supertrait_clause(&t.supertraits, |ty| self.display_type(ty));
        self.out.push_str(&supertraits);
        self.where_clause(&t.generics);
        if t.methods.is_empty() && t.types.is_empty() && !self.has_comments_inside(open) {
            self.out.push(';');
            self.trailing(t.span.end);
            self.out.push('\n');
            return;
        }
        self.out.push_str(" {");
        self.trailing_after_open_brace(open);
        self.out.push('\n');
        let mut prev = None;
        self.associated_types(&t.types, &mut prev);
        for method in &t.methods {
            let has_body = method.default_method == ir::DefaultMethod::WithBody;
            let end = match has_body && !method.is_const {
                true => method.body.span.start,
                false => method.span.end,
            };
            let header = Span::new(method.span.start, end);
            let regions = self.header_regions(method);
            self.attributes(&method.attrs, header, &regions, 4, prev);
            self.out.push_str("    ");
            self.out.push_str(visibility_prefix(method.visibility));
            if method.is_const {
                self.constant(method, Self::method_name(method), 4);
                self.trailing(method.span.end);
                self.out.push('\n');
                prev = Some(method.span.end);
                continue;
            }
            let name = Self::method_name(method);
            self.signature(method, name, &method.generics, has_body, 4);
            if has_body {
                self.block(&method.body, 4);
            } else {
                self.out.push(';');
            }
            self.trailing(method.span.end);
            self.out.push('\n');
            prev = Some(method.span.end);
        }
        let close = self.close_brace_for(open);
        self.comments_before(close.unwrap_or(t.span.end), 4, prev);
        self.out.push('}');
        self.trailing(t.span.end);
        self.out.push('\n');
    }

    fn impl_def(&mut self, i: &ir::ImplDef) {
        let open = self
            .open_brace_after(i.span.start)
            .filter(|open| *open < i.span.end);
        let header = Span::new(i.span.start, open.unwrap_or(i.span.end));
        self.attributes(&i.attrs, header, &[], 0, None);
        self.out.push_str(visibility_prefix(i.visibility));
        self.out.push_str("impl");
        self.out.push_str(&self.generic_params(&i.generics));
        self.out.push(' ');
        if i.is_inherent {
            if let Some(target) = i.target.as_ref() {
                self.out.push_str(&self.display_type(target));
            } else {
                self.out.push_str(&i.trait_name);
            }
            self.where_clause(&i.generics);
        } else {
            self.out.push_str(&i.trait_name);
            if !i.trait_args.is_empty() {
                self.out.push('[');
                self.out.push_str(
                    &i.trait_args
                        .iter()
                        .map(|ty| self.display_type(ty))
                        .collect::<Vec<_>>()
                        .join(", "),
                );
                self.out.push(']');
            }
            self.where_clause(&i.generics);
            if i.methods.is_empty() && i.types.is_empty() && !self.has_comments_inside(open) {
                self.out.push(';');
                self.trailing(i.span.end);
                self.out.push('\n');
                return;
            }
        }
        self.out.push_str(" {");
        self.trailing_after_open_brace(open);
        self.out.push('\n');
        let mut prev = None;
        self.associated_types(&i.types, &mut prev);
        for method in &i.methods {
            let end = match method.is_const {
                true => method.span.end,
                false => method.body.span.start,
            };
            let header = Span::new(method.span.start, end);
            let regions = self.header_regions(method);
            self.attributes(&method.attrs, header, &regions, 4, prev);
            self.out.push_str("    ");
            self.out.push_str(visibility_prefix(method.visibility));
            if method.is_const {
                self.constant(method, Self::method_name(method), 4);
                self.trailing(method.span.end);
                self.out.push('\n');
                prev = Some(method.span.end);
                continue;
            }
            let own = ir::own_generics(&i.generics, method);
            self.signature(method, Self::method_name(method), own, true, 4);
            self.block(&method.body, 4);
            self.trailing(method.body.span.end);
            self.out.push('\n');
            prev = Some(method.body.span.end);
        }
        let close = self.close_brace_for(open);
        self.comments_before(close.unwrap_or(i.span.end), 4, prev);
        self.out.push('}');
        self.trailing(i.span.end);
        self.out.push('\n');
    }

    // ---- blocks and statements -------------------------------------------

    fn block(&mut self, block: &ir::Block, indent: usize) {
        let in_head = std::mem::replace(&mut self.in_head, false);
        self.block_contents(block, indent);
        self.in_head = in_head;
    }

    fn block_contents(&mut self, block: &ir::Block, indent: usize) {
        self.out.push('{');
        let lines = self.layout.start_block(self.out.len());
        self.trailing_after_open_brace(Some(block.span.start));
        self.out.push('\n');
        let inner = indent + 4;
        let mut prev = None;
        // The head has the measure.
        let mut idx = usize::from(measure(block).is_some());
        while idx < block.stmts.len() {
            if let ir::Stmt::Let { name, expr, .. } = &block.stmts[idx] {
                if name.starts_with(crate::ir_builder::PLACE_INDEX_BINDING_PREFIX) {
                    self.place_indexes.insert(name.clone(), expr.clone());
                    idx += 1;
                    continue;
                }
            }
            let span = stmt_span(&block.stmts[idx]);
            let mut regions = stmt_nested_regions(&block.stmts[idx], self.source.as_ref());
            if let ir::Stmt::Assign { path, .. } = &block.stmts[idx] {
                for projection in path {
                    if let ir::PlaceProjection::Index { binding, .. } = projection {
                        if let Some(index) = self.place_indexes.get(binding) {
                            nested_regions(index, self.source.as_ref(), &mut regions);
                        }
                    }
                }
            }
            self.leading_hoisted(span, &regions, inner, prev);
            self.push_indent(inner);
            idx += if let Some(group) = let_match_group(&block.stmts[idx..]) {
                self.let_match(&group, inner);
                group.statements
            } else {
                match tuple_let_group(&block.stmts[idx..]) {
                    Some(group) => {
                        self.tuple_let(&group, inner);
                        group.statements
                    }
                    None => {
                        self.stmt(&block.stmts[idx], inner);
                        1
                    }
                }
            };
            self.trailing(span.end);
            self.out.push('\n');
            prev = Some(span.end);
        }

        if let Some(tail) = &block.tail {
            let mut regions = Vec::new();
            nested_regions(tail, self.source.as_ref(), &mut regions);
            self.leading_hoisted(tail.span, &regions, inner, prev);
            self.push_indent(inner);
            self.expr(tail, 0, inner);
            self.trailing(tail.span.end);
            self.out.push('\n');
            prev = Some(tail.span.end);
        }
        self.comments_before(block.span.end, inner, prev);
        self.push_indent(indent);
        self.layout.end_lines(lines, self.out.len());
        self.out.push('}');
    }

    /// The place an assignment writes. `*` stands before the place of the box,
    /// which needs parens when a field or an index follows: `(*b).next`.
    fn place(&mut self, target: &str, path: &[ir::PlaceProjection], indent: usize) {
        let Some((last, base)) = path.split_last() else {
            self.out.push_str(target);
            return;
        };
        let is_deref = |step: &ir::PlaceProjection| matches!(step, ir::PlaceProjection::Field { name, .. } if ast::is_dereference(name));
        if is_deref(last) {
            self.out.push('*');
            self.place(target, base, indent);
            return;
        }
        let parens = base.last().is_some_and(is_deref);
        if parens {
            self.out.push('(');
        }
        self.place(target, base, indent);
        if parens {
            self.out.push(')');
        }
        match last {
            ir::PlaceProjection::Field { name, .. } => {
                self.out.push('.');
                self.out.push_str(name);
            }
            ir::PlaceProjection::Index { binding, .. } => {
                self.out.push('[');
                match self.place_indexes.get(binding).cloned() {
                    Some(index) => self.expr(&index, 0, indent),
                    None => self.out.push_str(binding),
                }
                self.out.push(']');
            }
        }
    }

    fn stmt(&mut self, stmt: &ir::Stmt, indent: usize) {
        match stmt {
            ir::Stmt::Let {
                name,
                mutable,
                ty,
                expr,
                ..
            } => {
                self.out.push_str("let ");
                if *mutable {
                    self.out.push_str("mut ");
                }
                self.out.push_str(name);
                if let Some(ty) = ty {
                    self.out.push_str(": ");
                    self.out.push_str(&self.display_type(ty));
                }
                self.out.push_str(" = ");
                self.expr(expr, 0, indent);
                self.out.push(';');
            }
            ir::Stmt::Assign {
                target,
                path,
                op,
                expr,
                ..
            } => {
                self.place(target, path, indent);
                match op {
                    Some(op) => {
                        self.out.push(' ');
                        self.out.push_str(binop_info(*op).1);
                        self.out.push_str("= ");
                    }
                    None => self.out.push_str(" = "),
                }
                self.expr(expr, 0, indent);
                self.out.push(';');
            }
            ir::Stmt::Expr { expr, .. } => {
                self.expr(expr, 0, indent);
                self.out.push(';');
            }
            ir::Stmt::Return { expr, .. } => {
                self.out.push_str("return");
                if let Some(expr) = expr {
                    self.out.push(' ');
                    self.expr(expr, 0, indent);
                }
                self.out.push(';');
            }
            ir::Stmt::Assert { expr, message, .. } => {
                self.out.push_str("assert ");
                self.expr(expr, 0, indent);
                self.out.push_str("; // ");
                self.out.push_str(message);
            }
        }
    }

    fn let_match(&mut self, group: &LetMatchGroup<'_>, indent: usize) {
        self.out.push_str("let ");
        if group.mutable {
            self.out.push_str("mut ");
        }
        self.pattern(group.pattern, indent);
        let mut value = group.scrutinee;
        if let Some((ty, whole)) = whole_value(value) {
            if let Some(ty) = ty {
                self.out.push_str(": ");
                self.out.push_str(&self.display_type(ty));
            }
            value = whole;
        }
        self.out.push_str(" = ");
        self.expr(value, 0, indent);
        if let Some(else_block) = group.else_block {
            self.out.push_str(" else ");
            self.block(else_block, indent);
        }
        self.out.push(';');
    }

    fn tuple_let(&mut self, group: &TupleLetGroup<'_>, indent: usize) {
        let names = group
            .bindings
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        let pattern = self
            .source
            .as_ref()
            .and_then(|source| source.tuple_let_pattern(group.span.start))
            .filter(|(_, source_names)| *source_names == names);
        self.out.push_str("let ");
        match pattern {
            Some((pattern, _)) => self.let_pattern(pattern, indent),
            None => self.out.push_str(&render_destructure_pattern(group)),
        }
        if let Some(ty) = &group.ty {
            self.out.push_str(": ");
            self.out.push_str(&self.display_type(ty));
        }
        self.out.push_str(" = ");
        self.expr(group.expr, 0, indent);
        self.out.push(';');
    }

    // ---- expressions ------------------------------------------------------

    fn literal_text(&self, span: Span, matches: impl Fn(&TokenKind) -> bool) -> Option<&'a str> {
        self.source.as_ref()?.literal_text(span, matches)
    }

    /// Prints a literal as the source has it. It can have several lines.
    fn literal(&mut self, text: &str) {
        let start = self.out.len();
        self.layout.token(start..start + text.len());
        self.out.push_str(text);
    }

    /// `'label: ` before a labeled loop.
    fn loop_label(&mut self, label: Option<&str>) {
        if let Some(label) = label {
            self.out.push('\'');
            self.out.push_str(label);
            self.out.push_str(": ");
        }
    }

    /// Prints an expression that a block follows: a condition, a scrutinee,
    /// a contract or a struct invariant.
    fn head(&mut self, expr: &ir::Expr, parent_prec: u8, indent: usize) {
        let in_head = std::mem::replace(&mut self.in_head, true);
        self.expr(expr, parent_prec, indent);
        self.in_head = in_head;
    }

    /// Prints an expression and a space before the `{` of a block. When the operands are on
    /// several lines, the `{` is on the next one: the block has the same indentation.
    fn head_of_block(&mut self, expr: &ir::Expr, indent: usize) {
        let ir::ExprKind::Binary { op, .. } = &expr.kind else {
            self.head(expr, 0, indent);
            self.out.push(' ');
            return;
        };
        self.layout.open(self.out.len(), GroupKind::Chain, indent);
        self.chain = Chain::Operators(binop_info(*op).0);
        self.head(expr, 0, indent);
        self.layout.last_break(self.out.len(), 1, "");
        self.out.push(' ');
        self.layout.close(self.out.len());
    }

    /// Prints an expression inside brackets, where the rules of a head do
    /// not apply.
    fn nested(&mut self, expr: &ir::Expr, indent: usize) {
        let in_head = std::mem::replace(&mut self.in_head, false);
        self.expr(expr, 0, indent);
        self.in_head = in_head;
    }

    fn parenthesized(&mut self, expr: &ir::Expr, indent: usize) {
        self.out.push('(');
        self.nested(expr, indent);
        self.out.push(')');
    }

    /// Prints `(` when `needed`. Returns the state for `close_paren`.
    fn open_paren(&mut self, needed: bool) -> bool {
        let in_head = self.in_head;
        if needed {
            self.out.push('(');
            self.in_head = false;
        }
        in_head
    }

    fn close_paren(&mut self, needed: bool, in_head: bool) {
        if needed {
            self.out.push(')');
        }
        self.in_head = in_head;
    }

    fn expr(&mut self, expr: &ir::Expr, parent_prec: u8, indent: usize) {
        let chain = std::mem::take(&mut self.chain);
        // A prefix operator or a negative literal before `.field`, a call,
        // an index or `?` needs parens: `(-1).abs()`, not `-1.abs()`.
        if parent_prec >= POSTFIX_OPERAND_PREC && starts_with_prefix_operator(expr) {
            self.parenthesized(expr, indent);
            return;
        }
        if let Some(parts) = quantifier(expr) {
            let (word, binding) = (parts.word, parts.binding);
            self.out.push_str(&format!("{word} {binding} in "));
            match parts.domain {
                Domain::Values(values) => self.head(values, 0, indent),
                Domain::Range {
                    start,
                    end,
                    is_inclusive,
                } => {
                    self.head(start, RANGE_OPERAND_PREC, indent);
                    self.out.push_str(if is_inclusive { "..=" } else { ".." });
                    self.head(end, RANGE_OPERAND_PREC, indent);
                }
            }
            self.out.push(' ');
            let condition = match &parts.condition.kind {
                ir::ExprKind::Block { block }
                    if block.stmts.is_empty()
                        && !self.has_comments_inside(Some(block.span.start)) =>
                {
                    block.tail.as_deref()
                }
                ir::ExprKind::Block { .. } => None,
                _ => Some(parts.condition),
            };
            match (condition, &parts.condition.kind) {
                (None, ir::ExprKind::Block { block }) => self.block(block, indent),
                (condition, _) => {
                    self.out.push('{');
                    self.layout.open(self.out.len(), GroupKind::Chain, indent);
                    self.layout.line_break(self.out.len(), 1);
                    self.out.push(' ');
                    self.nested(condition.unwrap_or(parts.condition), indent);
                    self.layout.last_break(self.out.len(), 1, "");
                    self.out.push(' ');
                    self.layout.close(self.out.len());
                    self.out.push('}');
                }
            }
            return;
        }
        if let Some(rendered_for) = extract_for_syntax(expr) {
            self.loop_label(for_loop_label(expr));
            self.out.push_str("for ");
            self.out.push_str(&rendered_for.binding);
            self.out.push_str(" in ");
            match &rendered_for.iterable {
                RenderedIterable::Expr(iterable) => self.head(iterable, 0, indent),
                RenderedIterable::Range {
                    start,
                    end,
                    inclusive,
                } => {
                    self.head(start, RANGE_OPERAND_PREC, indent);
                    self.out.push_str(if *inclusive { "..=" } else { ".." });
                    self.head(end, RANGE_OPERAND_PREC, indent);
                }
            }
            self.out.push(' ');
            self.block(&rendered_for.body, indent);
            return;
        }
        if let Some(parts) = if_let_parts(expr) {
            self.out.push_str("if let ");
            self.pattern(parts.pattern, indent);
            self.out.push_str(" = ");
            self.head(parts.scrutinee, 0, indent);
            self.out.push(' ');
            self.block(parts.then_block, indent);
            let else_block = parts.else_block;
            // A missing `else` is the parser's empty, zero-width block.
            if !(else_block.stmts.is_empty()
                && else_block.tail.is_none()
                && else_block.span.start == else_block.span.end)
            {
                self.out.push_str(" else ");
                match else_if_expr(else_block) {
                    Some(nested) => self.expr(nested, 0, indent),
                    None => self.block(else_block, indent),
                }
            }
            return;
        }
        if let Some((pattern, scrutinee, body)) = while_let_parts(expr) {
            if let ir::ExprKind::Loop { label, .. } = &expr.kind {
                self.loop_label(label.as_deref());
            }
            self.out.push_str("while let ");
            self.pattern(pattern, indent);
            self.out.push_str(" = ");
            self.head(scrutinee, 0, indent);
            self.out.push(' ');
            self.block(body, indent);
            return;
        }
        if self.in_head && needs_parens_in_head(expr) {
            self.parenthesized(expr, indent);
            return;
        }

        match &expr.kind {
            ir::ExprKind::Int(v, ..) => {
                let value = *v;
                if let Some(text) = self.literal_text(
                    expr.span,
                    |kind| matches!(kind, TokenKind::Int(token) if token.value == value),
                ) {
                    self.literal(text);
                } else if let Some(meta) = expr.int_literal_metadata() {
                    self.out.push_str(&meta.raw_literal_text);
                    self.out.push_str(&meta.suffix_text);
                } else {
                    self.out.push_str(&v.to_string());
                }
            }
            ir::ExprKind::Float(v, ..) => {
                let value = *v;
                if let Some(text) = self.literal_text(expr.span, |kind| {
                    matches!(kind, TokenKind::Float(token)
                        if token.value.to_bits() == value.to_bits())
                }) {
                    self.literal(text);
                } else if let Some(meta) = expr.float_literal_metadata() {
                    self.out.push_str(&meta.raw_literal_text);
                    self.out.push_str(&meta.suffix_text);
                } else {
                    self.out.push_str(&render_float_literal(*v));
                }
            }
            ir::ExprKind::Bool(v) => self.out.push_str(if *v { "true" } else { "false" }),
            ir::ExprKind::Char(v) => {
                let value = *v;
                if let Some(text) = self.literal_text(
                    expr.span,
                    |kind| matches!(kind, TokenKind::Char(c) if *c == value),
                ) {
                    self.literal(text);
                } else {
                    self.out.push_str(&format!("{:?}", v));
                }
            }
            ir::ExprKind::String(v) => {
                if let Some(text) = self.literal_text(expr.span, |kind| {
                    // A template without interpolations parses to a plain string.
                    matches!(kind, TokenKind::String(s) if s == v)
                        || matches!(kind, TokenKind::Template(_))
                }) {
                    self.literal(text);
                } else {
                    self.out.push('"');
                    self.out.push_str(&escape_aic_string_literal(v));
                    self.out.push('"');
                }
            }
            ir::ExprKind::Unit => self.out.push_str("()"),
            ir::ExprKind::Var(v) => self.out.push_str(v),
            ir::ExprKind::Call { callee, args, .. }
                if args.len() == 1
                    && matches!(&callee.kind, ir::ExprKind::Var(name) if name.starts_with(ast::CAST_BUILTIN_PREFIX)) =>
            {
                let ir::ExprKind::Var(name) = &callee.kind else {
                    return;
                };
                // `as` binds tighter than binary operators and looser than
                // unary ones; parenthesize wherever an operand of either is
                // expected, so the printed form always parses back the same.
                let needs_parens = parent_prec >= PREFIX_OPERAND_PREC;
                let in_head = self.open_paren(needs_parens);
                self.expr(&args[0], PREFIX_OPERAND_PREC, indent);
                self.out.push_str(" as ");
                self.out
                    .push_str(&format_type_repr(&name[ast::CAST_BUILTIN_PREFIX.len()..]));
                self.close_paren(needs_parens, in_head);
            }
            ir::ExprKind::Call { callee, args, .. } if matches!(&callee.kind, ir::ExprKind::Var(name) if range_builtin_parts(name, args.len()).is_some()) =>
            {
                let ir::ExprKind::Var(name) = &callee.kind else {
                    return;
                };
                let Some((has_start, op)) = range_builtin_parts(name, args.len()) else {
                    return;
                };
                // Ranges bind loosest.
                let needs_parens = parent_prec > 0;
                let in_head = self.open_paren(needs_parens);
                let mut rest = args.iter();
                if has_start {
                    if let Some(start) = rest.next() {
                        self.expr(start, RANGE_OPERAND_PREC, indent);
                    }
                }
                self.out.push_str(op);
                if let Some(end) = rest.next() {
                    self.expr(end, RANGE_OPERAND_PREC, indent);
                }
                self.close_paren(needs_parens, in_head);
            }
            ir::ExprKind::Call { callee, args, .. }
                if args.len() == 2
                    && matches!(&callee.kind, ir::ExprKind::Var(name) if name == ast::INDEX_BUILTIN) =>
            {
                self.chain = calls_of(chain);
                self.expr(&args[0], POSTFIX_OPERAND_PREC, indent);
                self.out.push('[');
                self.nested(&args[1], indent);
                self.out.push(']');
            }
            ir::ExprKind::Call { callee, args, .. } if matches!(&callee.kind, ir::ExprKind::Var(name) if name == ast::VEC_LITERAL_BUILTIN) =>
            {
                let items: Vec<_> = args.iter().map(|it| ListItem::Value(None, it)).collect();
                self.list(("[", "]"), &items, LastComma::OnLines, indent);
            }
            ir::ExprKind::Call { callee, args, .. }
                if args.is_empty()
                    && matches!(&callee.kind, ir::ExprKind::Var(name) if name == "None") =>
            {
                // Canonical form of the legacy `None()` spelling.
                self.out.push_str("None");
            }
            ir::ExprKind::Call {
                callee,
                args,
                arg_names,
                type_args,
                is_path,
                ..
            } => {
                let is_part = chain == Chain::Calls;
                let is_chain = is_part || links(expr) >= CHAIN_LINKS;
                if is_chain && !is_part {
                    self.layout.open(self.out.len(), GroupKind::Chain, indent);
                }
                match &callee.kind {
                    ir::ExprKind::FieldAccess { base, field } if !ast::is_dereference(field) => {
                        if is_chain {
                            self.chain = Chain::Calls;
                        }
                        self.expr(base, POSTFIX_OPERAND_PREC, indent);
                        if is_chain && !names_value(base) {
                            self.layout.line_break(self.out.len(), 0);
                        }
                        self.out.push('.');
                        self.out.push_str(field);
                    }
                    _ => self.expr(callee, POSTFIX_OPERAND_PREC, indent),
                }
                if !type_args.is_empty() {
                    self.out.push_str("::[");
                    let rendered = type_args
                        .iter()
                        .map(|ty| self.display_type(ty))
                        .collect::<Vec<_>>();
                    self.out.push_str(&rendered.join(", "));
                    self.out.push(']');
                }
                if !*is_path {
                    let items = args.iter().enumerate().map(|(idx, arg)| {
                        let name = arg_names.get(idx).and_then(|name| name.as_deref());
                        ListItem::Value(name, arg)
                    });
                    let items: Vec<_> = items.collect();
                    self.list(("(", ")"), &items, LastComma::OnLines, indent);
                }
                if is_chain && !is_part {
                    self.layout.close(self.out.len());
                }
            }
            ir::ExprKind::TemplateLiteral { template, args } => {
                // The whole template is one token, so its source spelling
                // (prefix, escapes, interpolation spacing) can be kept as is.
                match self.literal_text(expr.span, |kind| matches!(kind, TokenKind::Template(_))) {
                    Some(text) => self.literal(text),
                    None => self.template_literal(template, args, indent),
                }
            }
            ir::ExprKind::Closure { .. } if parent_prec > 0 => {
                // A closure as an operand (`(|x| x + 1)(2)`) keeps its parens.
                self.parenthesized(expr, indent);
            }
            ir::ExprKind::Closure {
                params,
                ret_type,
                body,
            } => {
                let params = params.iter().map(|param| {
                    let ty = param.ty.map(|ty| self.display_type(&ty));
                    let ty = ty.map_or_else(String::new, |ty| format!(": {ty}"));
                    ListItem::Text(format!("{}{ty}", param.name), Some(param.span))
                });
                let params = params.collect::<Vec<_>>();
                self.list(("|", "|"), &params, LastComma::OnLines, indent);
                let inferred_ret = self
                    .type_map
                    .get(ret_type)
                    .is_some_and(|repr| repr == "<?>");
                if !inferred_ret {
                    self.out.push_str(" -> ");
                    self.out.push_str(&self.display_return_type(ret_type));
                    self.out.push(' ');
                    self.block(body, indent);
                } else if let (true, Some(value)) = (body.stmts.is_empty(), body.tail.as_deref()) {
                    // `|x| x + 1`; parenthesized where an operand is expected.
                    self.out.push(' ');
                    self.expr(value, 0, indent);
                } else {
                    self.out.push(' ');
                    self.block(body, indent);
                }
            }
            ir::ExprKind::If {
                cond,
                then_block,
                else_block,
            } => {
                self.out.push_str("if ");
                self.head_of_block(cond, indent);
                self.block(then_block, indent);
                // `if` without `else`: the parser's empty, zero-width block.
                if else_block.stmts.is_empty()
                    && else_block.tail.is_none()
                    && else_block.span.start == else_block.span.end
                {
                    return;
                }
                self.out.push_str(" else ");
                match else_if_expr(else_block) {
                    Some(nested) => self.expr(nested, 0, indent),
                    None => self.block(else_block, indent),
                }
            }
            ir::ExprKind::While { cond, body, label } => {
                self.loop_label(label.as_deref());
                self.out.push_str("while ");
                let (invariants, cond) = condition(cond);
                if invariants.is_empty() && measure(body).is_none() {
                    self.head_of_block(cond, indent);
                    self.block(body, indent);
                    return;
                }
                self.head(cond, 0, indent);
                let end = self.out.len();
                self.layout.open(end, GroupKind::Chain, indent);
                self.contract_clauses(invariants.iter().map(|it| ("invariant", *it)), indent);
                self.contract_clauses(measure_clause(body), indent);
                self.end_clauses(end, true);
                self.block(body, indent);
            }
            ir::ExprKind::Loop { body, label } => {
                self.loop_label(label.as_deref());
                self.out.push_str("loop ");
                self.block(body, indent);
            }
            ir::ExprKind::Break { expr, label } => {
                self.out.push_str("break");
                if let Some(label) = label {
                    self.out.push_str(" '");
                    self.out.push_str(label);
                }
                if let Some(expr) = expr {
                    self.out.push(' ');
                    self.expr(expr, 0, indent);
                }
            }
            ir::ExprKind::Return { expr } => {
                self.out.push_str("return");
                if let Some(expr) = expr {
                    self.out.push(' ');
                    self.expr(expr, 0, indent);
                }
            }
            ir::ExprKind::Continue { label } => {
                self.out.push_str("continue");
                if let Some(label) = label {
                    self.out.push_str(" '");
                    self.out.push_str(label);
                }
            }
            ir::ExprKind::Match {
                expr: scrutinee,
                arms,
            } => {
                self.out.push_str("match ");
                self.head_of_block(scrutinee, indent);
                self.out.push('{');
                let lines = self.layout.start_block(self.out.len());
                let open = self.open_brace_after(scrutinee.span.end);
                if open.is_some_and(|open| open < expr.span.end) {
                    self.trailing_after_open_brace(open);
                }
                self.out.push('\n');
                let inner = indent + 4;
                let mut prev = None;
                for arm in arms {
                    let mut regions = Vec::new();
                    for part in arm.guard.iter().chain(std::iter::once(&arm.body)) {
                        nested_regions(part, self.source.as_ref(), &mut regions);
                    }
                    self.leading_hoisted(arm.span, &regions, inner, prev);
                    self.push_indent(inner);
                    self.pattern(&arm.pattern, inner);
                    if let Some(guard) = &arm.guard {
                        self.out.push_str(" if ");
                        self.nested(guard, inner);
                    }
                    self.out.push_str(" => ");
                    self.nested(&arm.body, inner);
                    self.out.push(',');
                    self.trailing(arm.span.end);
                    self.out.push('\n');
                    prev = Some(arm.span.end);
                }
                self.comments_before(expr.span.end, inner, prev);
                self.push_indent(indent);
                self.layout.end_lines(lines, self.out.len());
                self.out.push('}');
            }
            ir::ExprKind::Binary { op, lhs, rhs } => {
                let (prec, op_str) = binop_info(*op);
                let needs_paren = prec < parent_prec;
                let in_head = self.open_paren(needs_paren);
                let is_part = chain == Chain::Operators(prec) && !needs_paren;
                if !is_part {
                    self.layout.open(self.out.len(), GroupKind::Chain, indent);
                }
                self.operand(*op, lhs, prec, indent);
                self.layout.line_break(self.out.len(), 1);
                self.out.push(' ');
                self.out.push_str(op_str);
                self.out.push(' ');
                self.operand(*op, rhs, prec + 1, indent);
                if !is_part {
                    self.layout.close(self.out.len());
                }
                self.close_paren(needs_paren, in_head);
            }
            ir::ExprKind::Unary { op, expr } => {
                let token = match op {
                    UnaryOp::Neg => "-",
                    UnaryOp::Not => "!",
                    UnaryOp::BitNot => "~",
                };
                self.out.push_str(token);
                self.expr(expr, PREFIX_OPERAND_PREC, indent);
            }
            ir::ExprKind::Borrow { mutable, expr } => {
                self.out.push('&');
                if *mutable {
                    self.out.push_str("mut ");
                }
                // `&&a` reads as the operator `&&`.
                let needs_paren = !mutable && matches!(expr.kind, ir::ExprKind::Borrow { .. });
                let in_head = self.open_paren(needs_paren);
                self.expr(expr, PREFIX_OPERAND_PREC, indent);
                self.close_paren(needs_paren, in_head);
            }
            ir::ExprKind::Await { expr } => {
                let needs_paren = matches!(
                    expr.kind,
                    ir::ExprKind::Binary { .. }
                        | ir::ExprKind::If { .. }
                        | ir::ExprKind::Match { .. }
                );
                self.out.push_str("await ");
                let in_head = self.open_paren(needs_paren);
                self.expr(expr, 9, indent);
                self.close_paren(needs_paren, in_head);
            }
            ir::ExprKind::Try { expr } => {
                let needs_paren = matches!(
                    expr.kind,
                    ir::ExprKind::Binary { .. }
                        | ir::ExprKind::If { .. }
                        | ir::ExprKind::Match { .. }
                );
                let in_head = self.open_paren(needs_paren);
                let prec = if needs_paren {
                    10
                } else {
                    self.chain = calls_of(chain);
                    POSTFIX_OPERAND_PREC
                };
                self.expr(expr, prec, indent);
                self.close_paren(needs_paren, in_head);
                self.out.push('?');
            }
            ir::ExprKind::UnsafeBlock { block } => {
                self.out.push_str("unsafe ");
                self.block(block, indent);
            }
            ir::ExprKind::Block { block } => match old_value(expr) {
                Some(old) => {
                    self.out.push_str("old(");
                    self.nested(old.value, indent);
                    self.out.push(')');
                }
                None => self.block(block, indent),
            },
            ir::ExprKind::StructInit { name, fields } => {
                if name == TUPLE_INTERNAL_NAME {
                    let mut indexed = fields
                        .iter()
                        .filter_map(|(field, expr, _)| {
                            field.parse::<usize>().ok().map(|idx| (idx, expr))
                        })
                        .collect::<Vec<_>>();
                    indexed.sort_by_key(|(idx, _)| *idx);
                    let items = indexed
                        .iter()
                        .map(|(_, value)| ListItem::Value(None, value));
                    let items: Vec<_> = items.collect();
                    let last_comma = comma_of_tuple(items.len());
                    self.list(("(", ")"), &items, last_comma, indent);
                } else {
                    self.out.push_str(name);
                    self.out.push(' ');
                    let items = fields
                        .iter()
                        .map(|(field, value, _)| ListItem::Value(Some(field.as_str()), value));
                    let items: Vec<_> = items.collect();
                    self.list(("{", "}"), &items, LastComma::OnLines, indent);
                }
            }
            ir::ExprKind::FieldAccess { base, field } if ast::is_dereference(field) => {
                self.out.push('*');
                self.expr(base, PREFIX_OPERAND_PREC, indent);
            }
            ir::ExprKind::FieldAccess { base, field } => {
                self.chain = calls_of(chain);
                self.expr(base, POSTFIX_OPERAND_PREC, indent);
                self.out.push('.');
                self.out.push_str(field);
            }
        }
    }

    /// Prints an operand of `op`. It keeps parentheses that make its order clear, also when
    /// the precedence says the same.
    fn operand(&mut self, op: BinOp, operand: &ir::Expr, prec: u8, indent: usize) {
        if let ir::ExprKind::Binary { op: inner, .. } = &operand.kind {
            let source = self.source.as_ref();
            if is_clearer_in_parens(op, *inner)
                && source.is_some_and(|it| it.has_parentheses(operand.span))
            {
                self.parenthesized(operand, indent);
                return;
            }
            let (outer, inner) = (binop_info(op).0, binop_info(*inner).0);
            if prec == outer && inner == outer {
                self.chain = Chain::Operators(outer);
            }
        }
        self.expr(operand, prec, indent);
    }

    fn template_literal(&mut self, template: &str, args: &[ir::Expr], indent: usize) {
        self.out.push('f');
        self.out.push('"');
        for (idx, text) in crate::ast::template_texts(template).iter().enumerate() {
            escape_template_literal_segment_into(&mut self.out, text);
            if let Some(arg) = args.get(idx) {
                self.out.push('{');
                self.nested(arg, indent);
                self.out.push('}');
            }
        }
        self.out.push('"');
    }

    fn pattern(&mut self, pattern: &ir::Pattern, indent: usize) {
        match &pattern.kind {
            ir::PatternKind::Wildcard => self.out.push('_'),
            ir::PatternKind::Var(v) => self.out.push_str(v),
            ir::PatternKind::Int(v, ..) => {
                let value = *v;
                if let Some(text) = self.literal_text(pattern.span, |kind| {
                    matches!(kind, TokenKind::Int(token)
                        if !value.is_negative() && token.value == value.magnitude())
                }) {
                    self.literal(text);
                } else if let Some(meta) = pattern.int_literal_metadata() {
                    // A negative literal pattern keeps the digits of its token.
                    if value.is_negative() && !meta.raw_literal_text.starts_with('-') {
                        self.out.push('-');
                    }
                    self.out.push_str(&meta.raw_literal_text);
                    self.out.push_str(&meta.suffix_text);
                } else {
                    self.out.push_str(&v.to_string());
                }
            }
            ir::PatternKind::Float(v) => {
                let value = *v;
                if let Some(text) = self.literal_text(pattern.span, |kind| {
                    matches!(kind, TokenKind::Float(token) if token.value.to_bits() == value.abs().to_bits())
                }) {
                    if value.is_sign_negative() {
                        self.out.push('-');
                    }
                    self.out.push_str(text);
                } else {
                    self.out.push_str(&render_float_literal(value));
                }
            }
            ir::PatternKind::Range {
                start,
                end,
                inclusive,
            } => self.out.push_str(&ast::render_range_pattern(
                start.as_ref(),
                end.as_ref(),
                *inclusive,
            )),
            ir::PatternKind::Binding { name, pattern } => {
                self.out.push_str(name);
                self.out.push_str(" @ ");
                self.pattern(pattern, indent);
            }
            ir::PatternKind::Char(v) => {
                let value = *v;
                if let Some(text) = self.literal_text(
                    pattern.span,
                    |kind| matches!(kind, TokenKind::Char(c) if *c == value),
                ) {
                    self.literal(text);
                } else {
                    self.out.push_str(&format!("{:?}", v));
                }
            }
            ir::PatternKind::String(v) => {
                if let Some(text) = self.literal_text(
                    pattern.span,
                    |kind| matches!(kind, TokenKind::String(s) if s == v),
                ) {
                    self.literal(text);
                } else {
                    self.out.push('"');
                    self.out.push_str(&escape_aic_string_literal(v));
                    self.out.push('"');
                }
            }
            ir::PatternKind::Bool(v) => self.out.push_str(if *v { "true" } else { "false" }),
            ir::PatternKind::Unit => self.out.push_str("()"),
            ir::PatternKind::Or { patterns } => {
                self.layout.open(self.out.len(), GroupKind::Chain, indent);
                for (idx, part) in patterns.iter().enumerate() {
                    if idx > 0 {
                        self.layout.line_break(self.out.len(), 1);
                        self.out.push_str(" | ");
                    }
                    self.pattern(part, indent);
                }
                self.layout.close(self.out.len());
            }
            ir::PatternKind::Variant { name, args } => {
                fn patterns(args: &[ir::Pattern]) -> Vec<ListItem<'_>> {
                    let patterns = args.iter().map(|arg| ListItem::Pattern(None, arg));
                    patterns.collect()
                }
                if name == TUPLE_INTERNAL_NAME {
                    let last_comma = comma_of_tuple(args.len());
                    self.list(("(", ")"), &patterns(args), last_comma, indent);
                } else {
                    self.out.push_str(name);
                    // `V((a, b))` is written `V(a, b)`.
                    let args = match args.as_slice() {
                        [ir::Pattern {
                            kind:
                                ir::PatternKind::Variant {
                                    name: tuple,
                                    args: items,
                                },
                            ..
                        }] if tuple == TUPLE_INTERNAL_NAME && items.len() > 1 => items,
                        _ => args,
                    };
                    if !args.is_empty() {
                        self.list(("(", ")"), &patterns(args), LastComma::OnLines, indent);
                    }
                }
            }
            ir::PatternKind::Struct {
                name,
                fields,
                has_rest,
            } => {
                self.out.push_str(name);
                let items = fields
                    .iter()
                    .map(|field| ListItem::Pattern(Some(&field.name), &field.pattern));
                let mut items: Vec<_> = items.collect();
                let mut last_comma = LastComma::OnLines;
                if *has_rest {
                    items.push(ListItem::Text("..".to_string(), None));
                    last_comma = LastComma::Never;
                }
                self.list((" { ", "}"), &items, last_comma, indent);
            }
        }
    }
}

/// What is behind the name of a variant.
struct Payload {
    brackets: (&'static str, &'static str),
    items: Vec<ListItem<'static>>,
    /// The span of the variant has the brackets.
    is_delimited: bool,
}

/// `a.b(1).c(2).d(3)` has two links behind its first call. A shorter chain breaks the
/// arguments of a call instead.
const CHAIN_LINKS: usize = 2;

/// The number of method calls in `expr` whose value comes from another call, or from another
/// expression that is no path.
fn links(expr: &ir::Expr) -> usize {
    let mut found = 0;
    let mut expr = expr;
    loop {
        expr = match &expr.kind {
            ir::ExprKind::Try { expr } => expr,
            ir::ExprKind::FieldAccess { base, field } if !ast::is_dereference(field) => base,
            ir::ExprKind::Call { callee, args, .. } => match &callee.kind {
                ir::ExprKind::Var(name) if name == ast::INDEX_BUILTIN && args.len() == 2 => {
                    &args[0]
                }
                ir::ExprKind::FieldAccess { base, field } if !ast::is_dereference(field) => {
                    found += usize::from(!names_value(base));
                    base
                }
                _ => return found,
            },
            _ => return found,
        };
    }
}

/// `a` and `a.b.c`
fn names_value(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Var(_) => true,
        ir::ExprKind::FieldAccess { base, field } => {
            !ast::is_dereference(field) && names_value(base)
        }
        _ => false,
    }
}

/// The chain of the first part of a call, an index or a `?` in `chain`.
fn calls_of(chain: Chain) -> Chain {
    match chain {
        Chain::Calls => Chain::Calls,
        Chain::None | Chain::Operators(_) => Chain::None,
    }
}

fn comma_of_tuple(items: usize) -> LastComma {
    match items {
        1 => LastComma::Always,
        _ => LastComma::OnLines,
    }
}

/// Whether parentheses around `inner`, an operand of `outer`, help a reader: few know the
/// order of `&&` and `||`, and of the operators for bits and all others.
fn is_clearer_in_parens(outer: BinOp, inner: BinOp) -> bool {
    let is_bit = |op| {
        matches!(
            op,
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr | BinOp::Ushr
        )
    };
    matches!((outer, inner), (BinOp::Or, BinOp::And))
        || (outer != inner && (is_bit(outer) || is_bit(inner)))
}

fn measure_clause(body: &ir::Block) -> Option<(&'static str, &ir::Expr)> {
    measure(body).map(|it| (DECREASES, it.value))
}

/// The condition of a `while` loop and its clauses, in the order of the source.
fn loop_head<'e>(
    cond: &'e ir::Expr,
    body: &'e ir::Block,
) -> impl Iterator<Item = &'e ir::Expr> + 'e {
    let (invariants, cond) = condition(cond);
    let measure = measure(body).map(|it| it.value);
    std::iter::once(cond).chain(invariants).chain(measure)
}

fn stmt_nested_regions(stmt: &ir::Stmt, source: Option<&SourceContext<'_>>) -> Vec<(usize, usize)> {
    let mut regions = Vec::new();
    match stmt {
        ir::Stmt::Let { expr, .. }
        | ir::Stmt::Assign { expr, .. }
        | ir::Stmt::Expr { expr, .. }
        | ir::Stmt::Assert { expr, .. } => nested_regions(expr, source, &mut regions),
        ir::Stmt::Return { expr, .. } => {
            if let Some(expr) = expr {
                nested_regions(expr, source, &mut regions);
            }
        }
    }
    regions
}

/// Source ranges inside `expr` that the printer lays out over several lines
/// with their own comment slots: blocks, and `match` bodies (from the end of
/// the scrutinee). Each range is exactly what the nested printer consumes
/// comments from. Nested ranges are not listed separately.
fn nested_regions(
    expr: &ir::Expr,
    source: Option<&SourceContext<'_>>,
    out: &mut Vec<(usize, usize)>,
) {
    let block_region = |block: &ir::Block| (block.span.start, block.span.end);
    if let Some(rendered) = extract_for_syntax(expr) {
        match &rendered.iterable {
            RenderedIterable::Expr(iterable) => nested_regions(iterable, source, out),
            RenderedIterable::Range { start, end, .. } => {
                nested_regions(start, source, out);
                nested_regions(end, source, out);
            }
        }
        out.push(block_region(&rendered.body));
        return;
    }
    match &expr.kind {
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            nested_regions(cond, source, out);
            out.push(block_region(then_block));
            match else_if_expr(else_block) {
                Some(nested) => nested_regions(nested, source, out),
                None => out.push(block_region(else_block)),
            }
        }
        ir::ExprKind::While { cond, body, .. } => {
            for expr in loop_head(cond, body) {
                nested_regions(expr, source, out);
            }
            out.push(block_region(body));
        }
        ir::ExprKind::Loop { body, .. } => out.push(block_region(body)),
        ir::ExprKind::Closure { params, body, .. } => {
            let last = params.last().map(|param| param.span.end);
            out.extend(last.and_then(|end| source?.list_with_comments(end)));
            out.push(block_region(body));
        }
        ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
            out.push(block_region(block))
        }
        ir::ExprKind::Match {
            expr: scrutinee, ..
        } => {
            nested_regions(scrutinee, source, out);
            out.push((scrutinee.span.end, expr.span.end));
        }
        ir::ExprKind::Call {
            callee,
            args,
            is_path,
            ..
        } => {
            nested_regions(callee, source, out);
            // An index, a range or a conversion has no list.
            let name = match &callee.kind {
                ir::ExprKind::Var(name) => name.as_str(),
                _ => "",
            };
            let is_list = !is_path
                && name != ast::INDEX_BUILTIN
                && !name.starts_with(ast::CAST_BUILTIN_PREFIX)
                && range_builtin_parts(name, args.len()).is_none();
            let list = args.last().filter(|_| is_list);
            match list.and_then(|last| source?.list_with_comments(last.span.end)) {
                Some(list) => out.push(list),
                None => args.iter().for_each(|arg| nested_regions(arg, source, out)),
            }
        }
        ir::ExprKind::TemplateLiteral { args, .. } => {
            args.iter().for_each(|arg| nested_regions(arg, source, out));
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            nested_regions(lhs, source, out);
            nested_regions(rhs, source, out);
        }
        ir::ExprKind::Unary { expr, .. }
        | ir::ExprKind::Borrow { expr, .. }
        | ir::ExprKind::Await { expr }
        | ir::ExprKind::Try { expr } => nested_regions(expr, source, out),
        ir::ExprKind::Break { expr, .. } | ir::ExprKind::Return { expr } => {
            if let Some(expr) = expr {
                nested_regions(expr, source, out);
            }
        }
        ir::ExprKind::StructInit { fields, .. } => {
            let last = fields.last().map(|(_, value, _)| value.span.end);
            match last.and_then(|end| source?.list_with_comments(end)) {
                Some(list) => out.push(list),
                None => fields
                    .iter()
                    .for_each(|(_, expr, _)| nested_regions(expr, source, out)),
            }
        }
        ir::ExprKind::FieldAccess { base, .. } => nested_regions(base, source, out),
        ir::ExprKind::Int(..)
        | ir::ExprKind::Float(..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_)
        | ir::ExprKind::Continue { .. } => {}
    }
}

/// The nested `if` of an `else if` chain. The parser wraps it in a block
/// with the same span; an explicit `else { if .. }` block has its own span.
fn else_if_expr(else_block: &ir::Block) -> Option<&ir::Expr> {
    let tail = else_block.tail.as_deref()?;
    let is_else_if = else_block.stmts.is_empty()
        && (matches!(tail.kind, ir::ExprKind::If { .. }) || if_let_parts(tail).is_some())
        && tail.span == else_block.span
        && extract_for_syntax(tail).is_none();
    is_else_if.then_some(tail)
}

/// Parts of a desugared `if let P = e { .. } else { .. }`.
struct IfLetParts<'e> {
    pattern: &'e ir::Pattern,
    scrutinee: &'e ir::Expr,
    then_block: &'e ir::Block,
    else_block: &'e ir::Block,
}

fn if_let_parts(expr: &ir::Expr) -> Option<IfLetParts<'_>> {
    let ir::ExprKind::Match {
        expr: scrutinee,
        arms,
    } = &expr.kind
    else {
        return None;
    };
    let [then_arm, else_arm] = arms.as_slice() else {
        return None;
    };
    if !matches!(&else_arm.pattern.kind, ir::PatternKind::Var(name) if name == ast::IF_LET_ELSE_BINDING)
        || then_arm.guard.is_some()
    {
        return None;
    }
    let (ir::ExprKind::Block { block: then_block }, ir::ExprKind::Block { block: else_block }) =
        (&then_arm.body.kind, &else_arm.body.kind)
    else {
        return None;
    };
    Some(IfLetParts {
        pattern: &then_arm.pattern,
        scrutinee,
        then_block,
        else_block,
    })
}

/// Pattern, scrutinee and body of a desugared `while let P = e { .. }`.
fn while_let_parts(expr: &ir::Expr) -> Option<(&ir::Pattern, &ir::Expr, &ir::Block)> {
    let ir::ExprKind::Loop { body, .. } = &expr.kind else {
        return None;
    };
    let tail = body.tail.as_deref().filter(|_| body.stmts.is_empty())?;
    let ir::ExprKind::Match {
        expr: scrutinee,
        arms,
    } = &tail.kind
    else {
        return None;
    };
    let [body_arm, end_arm] = arms.as_slice() else {
        return None;
    };
    let is_marker = matches!(&end_arm.pattern.kind, ir::PatternKind::Var(name) if name == ast::WHILE_LET_END_BINDING);
    let ir::ExprKind::Block { block } = &body_arm.body.kind else {
        return None;
    };
    (is_marker && body_arm.guard.is_none()).then_some((&body_arm.pattern, &**scrutinee, block))
}

/// A desugared `let [mut] P[: T] = e [else { .. }];` and how many statements it
/// spans (one, or the temporary plus one projection per binding).
struct LetMatchGroup<'s> {
    mutable: bool,
    pattern: &'s ir::Pattern,
    scrutinee: &'s ir::Expr,
    else_block: Option<&'s ir::Block>,
    statements: usize,
}

/// The pattern, the matched value, the value of the arm and the `else` block.
type LetMatch<'s> = (
    &'s ir::Pattern,
    &'s ir::Expr,
    &'s ir::Expr,
    Option<&'s ir::Block>,
);

fn let_match(expr: &ir::Expr) -> Option<LetMatch<'_>> {
    let ir::ExprKind::Match {
        expr: scrutinee,
        arms,
    } = &expr.kind
    else {
        return None;
    };
    if ast::is_let_match(expr.span, arms.iter().map(|arm| arm.span)) {
        return Some((&arms[0].pattern, scrutinee, &arms[0].body, None));
    }
    let [value_arm, else_arm] = arms.as_slice() else {
        return None;
    };
    if !matches!(&else_arm.pattern.kind, ir::PatternKind::Var(name) if name == ast::LET_ELSE_BINDING)
    {
        return None;
    }
    let ir::ExprKind::Block { block } = &else_arm.body.kind else {
        return None;
    };
    Some((&value_arm.pattern, scrutinee, &value_arm.body, Some(block)))
}

/// The type and the value in the matched value `{ let whole: T = e; whole }`.
fn whole_value(expr: &ir::Expr) -> Option<(Option<&ir::TypeId>, &ir::Expr)> {
    let ir::ExprKind::Block { block } = &expr.kind else {
        return None;
    };
    match block.stmts.as_slice() {
        [ir::Stmt::Let { name, ty, expr, .. }] if name == ast::LET_WHOLE_BINDING => {
            Some((ty.as_ref(), expr))
        }
        _ => None,
    }
}

fn let_match_group(stmts: &[ir::Stmt]) -> Option<LetMatchGroup<'_>> {
    match stmts.first()? {
        ir::Stmt::Expr { expr, .. } => {
            let (pattern, scrutinee, value, else_block) = let_match(expr)?;
            matches!(value.kind, ir::ExprKind::Unit).then_some(LetMatchGroup {
                mutable: false,
                pattern,
                scrutinee,
                else_block,
                statements: 1,
            })
        }
        ir::Stmt::Let {
            name,
            mutable,
            ty: None,
            expr,
            ..
        } => {
            let (pattern, scrutinee, value, else_block) = let_match(expr)?;
            if !name.starts_with(ast::LET_ELSE_TMP_PREFIX) {
                let single = matches!(&value.kind, ir::ExprKind::Var(bound) if bound == name);
                return single.then_some(LetMatchGroup {
                    mutable: *mutable,
                    pattern,
                    scrutinee,
                    else_block,
                    statements: 1,
                });
            }
            let mut projections = 0;
            let mut binding_mutable = false;
            for stmt in &stmts[1..] {
                let ir::Stmt::Let { mutable, expr, .. } = stmt else {
                    break;
                };
                if tuple_field_path(expr, name).is_none_or(|path| path != [projections]) {
                    break;
                }
                binding_mutable |= *mutable;
                projections += 1;
            }
            Some(LetMatchGroup {
                mutable: binding_mutable,
                pattern,
                scrutinee,
                else_block,
                statements: 1 + projections,
            })
        }
        _ => None,
    }
}

#[derive(Debug, Clone)]
enum RenderedIterable {
    Expr(ir::Expr),
    Range {
        start: ir::Expr,
        end: ir::Expr,
        inclusive: bool,
    },
}

#[derive(Debug, Clone)]
struct RenderedFor {
    binding: String,
    iterable: RenderedIterable,
    body: ir::Block,
}

/// The label of the loop a desugared `for` expression contains.
fn for_loop_label(expr: &ir::Expr) -> Option<&str> {
    let ir::ExprKind::If { then_block, .. } = &expr.kind else {
        return None;
    };
    match then_block.tail.as_deref().map(|tail| &tail.kind) {
        Some(ir::ExprKind::Loop { label, .. }) => label.as_deref(),
        _ => None,
    }
}

fn extract_for_syntax(expr: &ir::Expr) -> Option<RenderedFor> {
    let ir::ExprKind::If {
        cond,
        then_block,
        else_block,
    } = &expr.kind
    else {
        return None;
    };
    if !matches!(cond.kind, ir::ExprKind::Bool(true)) || !is_unit_block(else_block) {
        return None;
    }
    let loop_expr = then_block.tail.as_ref()?;
    let ir::ExprKind::Loop {
        body: loop_body, ..
    } = &loop_expr.kind
    else {
        return None;
    };

    match then_block.stmts.len() {
        1 => extract_iter_for(&then_block.stmts, loop_body),
        2 => extract_range_for(&then_block.stmts, loop_body)
            .or_else(|| extract_vec_for(&then_block.stmts, loop_body)),
        3 => extract_range_for(&then_block.stmts, loop_body),
        _ => None,
    }
}

fn is_var(expr: &ir::Expr, expected: &str) -> bool {
    matches!(&expr.kind, ir::ExprKind::Var(name) if name == expected)
}

fn is_field_of_var(expr: &ir::Expr, var: &str, expected_field: &str) -> bool {
    matches!(&expr.kind, ir::ExprKind::FieldAccess { base, field }
        if field == expected_field && is_var(base, var))
}

/// Single-argument call of the named function.
fn call_arg<'e>(expr: &'e ir::Expr, function: &str) -> Option<&'e ir::Expr> {
    let ir::ExprKind::Call { callee, args, .. } = &expr.kind else {
        return None;
    };
    (is_var(callee, function) && args.len() == 1).then(|| &args[0])
}

/// Recognizes the parser's desugaring of `for x in iterable { .. }`:
/// `let mut it = aic_for_into_iter(iterable); loop { let step =
/// aic_for_next_iter(it); match step.item { Some(x) => if true { it =
/// step.iter; .. } else { () }, None => break }; }`.
fn extract_iter_for(stmts: &[ir::Stmt], loop_body: &ir::Block) -> Option<RenderedFor> {
    let ir::Stmt::Let {
        name: iter_name,
        mutable: true,
        ty: None,
        expr: init,
        ..
    } = &stmts[0]
    else {
        return None;
    };
    let iterable = call_arg(init, "aic_for_into_iter")?;

    if loop_body.stmts.len() != 2 || loop_body.tail.is_some() {
        return None;
    }
    let ir::Stmt::Let {
        name: step_name,
        mutable: false,
        ty: None,
        expr: next,
        ..
    } = &loop_body.stmts[0]
    else {
        return None;
    };
    if !call_arg(next, "aic_for_next_iter").is_some_and(|arg| is_var(arg, iter_name)) {
        return None;
    }
    let ir::Stmt::Expr {
        expr: match_expr, ..
    } = &loop_body.stmts[1]
    else {
        return None;
    };
    let ir::ExprKind::Match {
        expr: scrutinee,
        arms,
    } = &match_expr.kind
    else {
        return None;
    };
    if !is_field_of_var(scrutinee, step_name, "item") || arms.len() != 2 {
        return None;
    }

    let (arm_some, arm_none) = (&arms[0], &arms[1]);
    let binding = match &arm_some.pattern.kind {
        ir::PatternKind::Variant { name, args } if name == "Some" && args.len() == 1 => {
            match &args[0].kind {
                ir::PatternKind::Var(binding) => binding.clone(),
                _ => return None,
            }
        }
        _ => return None,
    };
    if arm_some.guard.is_some()
        || arm_none.guard.is_some()
        || !matches!(&arm_none.pattern.kind,
            ir::PatternKind::Variant { name, args } if name == "None" && args.is_empty())
        || !is_break_none_expr(&arm_none.body)
    {
        return None;
    }

    let some_then = extract_if_true_then_block(&arm_some.body)?;
    if some_then.tail.is_some() {
        return None;
    }
    match some_then.stmts.first() {
        Some(ir::Stmt::Assign {
            target, path, expr, ..
        }) if path.is_empty()
            && target == iter_name
            && is_field_of_var(expr, step_name, "iter") => {}
        _ => return None,
    }

    // `for _ in ..` starts with `$for_discard_item(item, it);`.
    let (binding, body_start) = match some_then.stmts.get(1) {
        Some(ir::Stmt::Expr { expr, .. }) if is_for_discard_item(expr, &binding, iter_name) => {
            (ast::DISCARD_BINDING.to_string(), 2)
        }
        _ => (binding, 1),
    };

    Some(RenderedFor {
        binding,
        iterable: RenderedIterable::Expr(iterable.clone()),
        body: ir::Block {
            node: some_then.node,
            stmts: some_then.stmts[body_start..].to_vec(),
            tail: None,
            span: some_then.span,
        },
    })
}

/// `$for_discard_item(item, iter)`, the item discard of `for _ in ..`.
fn is_for_discard_item(expr: &ir::Expr, item: &str, iter: &str) -> bool {
    let ir::ExprKind::Call { callee, args, .. } = &expr.kind else {
        return false;
    };
    is_var(callee, ast::FOR_DISCARD_ITEM_BUILTIN)
        && matches!(args.as_slice(), [found, state] if is_var(found, item) && is_var(state, iter))
}

fn extract_vec_for(stmts: &[ir::Stmt], loop_body: &ir::Block) -> Option<RenderedFor> {
    let (iter_name, iterable_expr) = match &stmts[0] {
        ir::Stmt::Let {
            name,
            mutable,
            expr,
            ..
        } if !*mutable => (name.as_str(), expr.clone()),
        _ => return None,
    };
    let index_name = match &stmts[1] {
        ir::Stmt::Let {
            name,
            mutable,
            expr,
            ..
        } if *mutable && matches!(expr.kind, ir::ExprKind::Int(0, ..)) => name.as_str(),
        _ => return None,
    };

    if loop_body.stmts.len() != 1 || loop_body.tail.is_some() {
        return None;
    }
    let ir::Stmt::Expr {
        expr: match_expr, ..
    } = &loop_body.stmts[0]
    else {
        return None;
    };
    let ir::ExprKind::Match {
        expr: scrutinee,
        arms,
    } = &match_expr.kind
    else {
        return None;
    };
    if arms.len() != 2 {
        return None;
    }

    let ir::ExprKind::Call { callee, args, .. } = &scrutinee.kind else {
        return None;
    };
    let ir::ExprKind::Var(callee_name) = &callee.kind else {
        return None;
    };
    if callee_name != "aic_vec_get_intrinsic" || args.len() != 2 {
        return None;
    }
    if !matches!(&args[0].kind, ir::ExprKind::Var(name) if name == iter_name) {
        return None;
    }
    if !matches!(&args[1].kind, ir::ExprKind::Var(name) if name == index_name) {
        return None;
    }

    let arm_some = &arms[0];
    let arm_none = &arms[1];

    let binding = match &arm_some.pattern.kind {
        ir::PatternKind::Variant { name, args } if name == "Some" && args.len() == 1 => {
            match &args[0].kind {
                ir::PatternKind::Var(binding) => binding.clone(),
                _ => return None,
            }
        }
        _ => return None,
    };
    if arm_some.guard.is_some() {
        return None;
    }
    if !matches!(
        arm_none.pattern.kind,
        ir::PatternKind::Variant { ref name, ref args }
            if name == "None" && args.is_empty()
    ) || arm_none.guard.is_some()
        || !is_break_none_expr(&arm_none.body)
    {
        return None;
    }

    let some_then = extract_if_true_then_block(&arm_some.body)?;
    if some_then.stmts.is_empty() || some_then.tail.is_some() {
        return None;
    }
    let ir::Stmt::Assign {
        target, path, expr, ..
    } = &some_then.stmts[0]
    else {
        return None;
    };
    if !path.is_empty() || target != index_name || !is_increment_expr(expr, index_name) {
        return None;
    }

    let body = ir::Block {
        node: some_then.node,
        stmts: some_then.stmts[1..].to_vec(),
        tail: None,
        span: some_then.span,
    };

    Some(RenderedFor {
        binding,
        iterable: RenderedIterable::Expr(iterable_expr),
        body,
    })
}

/// `for i in a..b`, or `for i in a..=b` with its third `done` binding
/// (see the parser's `desugar_for_range`).
fn extract_range_for(stmts: &[ir::Stmt], loop_body: &ir::Block) -> Option<RenderedFor> {
    let done_name = match stmts.get(2) {
        None => None,
        Some(ir::Stmt::Let {
            name,
            mutable: true,
            expr,
            ..
        }) if matches!(expr.kind, ir::ExprKind::Bool(false)) => Some(name.as_str()),
        Some(_) => return None,
    };
    let inclusive = done_name.is_some();
    let (cur_name, start_expr) = match &stmts[0] {
        ir::Stmt::Let {
            name,
            mutable,
            expr,
            ..
        } if *mutable => (name.as_str(), expr.clone()),
        _ => return None,
    };
    let (end_name, end_expr) = match &stmts[1] {
        ir::Stmt::Let {
            name,
            mutable,
            expr,
            ..
        } if !*mutable => (name.as_str(), expr.clone()),
        _ => return None,
    };

    if loop_body.stmts.len() != 1 || loop_body.tail.is_some() {
        return None;
    }
    let ir::Stmt::Expr { expr: if_expr, .. } = &loop_body.stmts[0] else {
        return None;
    };
    let ir::ExprKind::If {
        cond,
        then_block,
        else_block,
    } = &if_expr.kind
    else {
        return None;
    };

    let cond = match done_name {
        // `!done && cur <= end`
        Some(done) => {
            let ir::ExprKind::Binary {
                op: BinOp::And,
                lhs: not_done,
                rhs: in_range,
            } = &cond.kind
            else {
                return None;
            };
            let ir::ExprKind::Unary {
                op: UnaryOp::Not,
                expr: flag,
            } = &not_done.kind
            else {
                return None;
            };
            if !matches!(&flag.kind, ir::ExprKind::Var(name) if name == done) {
                return None;
            }
            in_range.as_ref()
        }
        None => cond.as_ref(),
    };
    let ir::ExprKind::Binary { op, lhs, rhs } = &cond.kind else {
        return None;
    };
    if *op != if inclusive { BinOp::Le } else { BinOp::Lt } {
        return None;
    }
    if !matches!(&lhs.kind, ir::ExprKind::Var(name) if name == cur_name) {
        return None;
    }
    if !matches!(&rhs.kind, ir::ExprKind::Var(name) if name == end_name) {
        return None;
    }
    if !else_block.stmts.is_empty()
        || else_block
            .tail
            .as_ref()
            .is_none_or(|tail| !is_break_none_expr(tail))
    {
        return None;
    }
    if then_block.stmts.len() < 2 || then_block.tail.is_some() {
        return None;
    }

    let binding = match &then_block.stmts[0] {
        ir::Stmt::Let {
            name,
            mutable,
            expr,
            ..
        } if !*mutable && matches!(&expr.kind, ir::ExprKind::Var(source) if source == cur_name) => {
            name.clone()
        }
        _ => return None,
    };
    let is_increment = |stmt: &ir::Stmt| {
        matches!(stmt, ir::Stmt::Assign {
            target, path, expr, ..
        } if path.is_empty() && target == cur_name && is_range_step_expr(expr, cur_name))
    };
    match (&then_block.stmts[1], done_name) {
        (stmt, None) if is_increment(stmt) => {}
        // `if cur == end { done = true; } else { cur = $for_range_step(cur); }`
        (ir::Stmt::Expr { expr, .. }, Some(done)) => {
            let ir::ExprKind::If {
                cond,
                then_block: last,
                else_block: step,
            } = &expr.kind
            else {
                return None;
            };
            let at_end = matches!(&cond.kind, ir::ExprKind::Binary { op: BinOp::Eq, lhs, rhs }
                if matches!(&lhs.kind, ir::ExprKind::Var(name) if name == cur_name)
                    && matches!(&rhs.kind, ir::ExprKind::Var(name) if name == end_name));
            let sets_done = matches!(last.stmts.as_slice(), [ir::Stmt::Assign { target, path, expr, .. }]
                if target == done && path.is_empty() && matches!(expr.kind, ir::ExprKind::Bool(true)));
            let steps = matches!(step.stmts.as_slice(), [stmt] if is_increment(stmt));
            if !(at_end && sets_done && steps && last.tail.is_none() && step.tail.is_none()) {
                return None;
            }
        }
        _ => return None,
    }

    let body = ir::Block {
        node: then_block.node,
        stmts: then_block.stmts[2..].to_vec(),
        tail: None,
        span: then_block.span,
    };

    Some(RenderedFor {
        binding,
        iterable: RenderedIterable::Range {
            start: start_expr,
            end: end_expr,
            inclusive,
        },
        body,
    })
}

fn extract_if_true_then_block(expr: &ir::Expr) -> Option<&ir::Block> {
    let ir::ExprKind::If {
        cond,
        then_block,
        else_block,
    } = &expr.kind
    else {
        return None;
    };
    if !matches!(cond.kind, ir::ExprKind::Bool(true)) || !is_unit_block(else_block) {
        return None;
    }
    Some(then_block)
}

fn is_unit_block(block: &ir::Block) -> bool {
    block.stmts.is_empty()
        && block
            .tail
            .as_ref()
            .is_none_or(|tail| matches!(tail.kind, ir::ExprKind::Unit))
}

fn is_break_none_expr(expr: &ir::Expr) -> bool {
    matches!(
        expr.kind,
        ir::ExprKind::Break {
            expr: None,
            label: None
        }
    )
}

fn is_increment_expr(expr: &ir::Expr, target: &str) -> bool {
    let ir::ExprKind::Binary { op, lhs, rhs } = &expr.kind else {
        return false;
    };
    *op == BinOp::Add
        && matches!(&lhs.kind, ir::ExprKind::Var(name) if name == target)
        && matches!(&rhs.kind, ir::ExprKind::Int(1, ..))
}

/// `$for_range_step(target)`, the counter step of a range `for` loop.
fn is_range_step_expr(expr: &ir::Expr, target: &str) -> bool {
    let ir::ExprKind::Call { callee, args, .. } = &expr.kind else {
        return false;
    };
    is_var(callee, crate::ast::FOR_RANGE_STEP_BUILTIN)
        && matches!(args.as_slice(), [arg] if is_var(arg, target))
}

fn render_float_literal(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_string()
    } else if value == f64::INFINITY {
        "inf".to_string()
    } else if value == f64::NEG_INFINITY {
        "-inf".to_string()
    } else {
        let mut text = format!("{value}");
        if !text.contains('.') && !text.contains('e') && !text.contains('E') {
            text.push_str(".0");
        }
        text
    }
}

pub(crate) fn escape_aic_string_literal(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '\0' => escaped.push_str("\\0"),
            '\u{0001}'..='\u{001F}' | '\u{007F}' => {
                let _ = write!(&mut escaped, "\\u{{{:X}}}", ch as u32);
            }
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn escape_template_literal_segment_into(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '{' => out.push_str("{{"),
            '}' => out.push_str("}}"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            '\u{0001}'..='\u{001F}' | '\u{007F}' => {
                let _ = write!(out, "\\u{{{:X}}}", ch as u32);
            }
            _ => out.push(ch),
        }
    }
}

fn type_map(program: &ir::Program) -> BTreeMap<ir::TypeId, String> {
    program
        .types
        .iter()
        .map(|ty| (ty.id, ty.repr.clone()))
        .collect()
}

/// Parent precedence for operands of prefix operators, field access and
/// calls: above every binary operator, so a binary operand keeps its parens.
const PREFIX_OPERAND_PREC: u8 = 11;

/// Parent precedence for the operands of a range: above nothing but the
/// range itself, so `a + 1..b` keeps no parens and a nested range does.
const RANGE_OPERAND_PREC: u8 = 1;

/// For a range builtin with `argc` arguments: whether it has a start, and
/// its operator.
fn range_builtin_parts(name: &str, argc: usize) -> Option<(bool, &'static str)> {
    Some(match (name, argc) {
        (ast::RANGE_BUILTIN, 2) => (true, ".."),
        (ast::RANGE_INCLUSIVE_BUILTIN, 2) => (true, "..="),
        (ast::RANGE_FROM_BUILTIN, 1) => (true, ".."),
        (ast::RANGE_TO_BUILTIN, 1) => (false, ".."),
        (ast::RANGE_TO_INCLUSIVE_BUILTIN, 1) => (false, "..="),
        (ast::RANGE_FULL_BUILTIN, 0) => (false, ".."),
        _ => return None,
    })
}

/// Parent precedence for the operand of `.field`, a call, an index or `?`:
/// prefix operators there need parens too.
const POSTFIX_OPERAND_PREC: u8 = 12;

/// Expressions that a head (a condition, scrutinee or contract) can only
/// hold in parentheses, because the parser reads the `{` of the block that
/// follows, or their own `{`, differently there.
fn needs_parens_in_head(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::StructInit { name, .. } => name != TUPLE_INTERNAL_NAME,
        ir::ExprKind::Block { .. } => old_value(expr).is_none() && quantifier(expr).is_none(),
        ir::ExprKind::Closure { .. } => true,
        // `if return {` would read the block as the returned value.
        ir::ExprKind::Break { expr, .. } | ir::ExprKind::Return { expr } => expr.is_none(),
        _ => false,
    }
}

/// Expressions printed with a leading prefix operator.
fn starts_with_prefix_operator(expr: &ir::Expr) -> bool {
    match &expr.kind {
        ir::ExprKind::Unary { .. } | ir::ExprKind::Borrow { .. } | ir::ExprKind::Await { .. } => {
            true
        }
        ir::ExprKind::Float(v, ..) => v.is_sign_negative(),
        ir::ExprKind::FieldAccess { field, .. } => ast::is_dereference(field),
        _ => false,
    }
}

fn binop_info(op: BinOp) -> (u8, &'static str) {
    match op {
        BinOp::Or => (1, "||"),
        BinOp::And => (2, "&&"),
        BinOp::BitOr => (3, "|"),
        BinOp::BitXor => (4, "^"),
        BinOp::BitAnd => (5, "&"),
        BinOp::Eq => (6, "=="),
        BinOp::Ne => (6, "!="),
        BinOp::Lt => (7, "<"),
        BinOp::Le => (7, "<="),
        BinOp::Gt => (7, ">"),
        BinOp::Ge => (7, ">="),
        BinOp::Shl => (8, "<<"),
        BinOp::Shr => (8, ">>"),
        BinOp::Ushr => (8, ">>>"),
        BinOp::Add => (9, "+"),
        BinOp::Sub => (9, "-"),
        BinOp::Mul => (10, "*"),
        BinOp::Div => (10, "/"),
        BinOp::Mod => (10, "%"),
    }
}

#[cfg(test)]
mod tests {
    use crate::{ir_builder::build, lexer::recorded::lex_with_comments, parser::parse};

    use super::{format_program, format_source, verify_formatted, FormatError};

    /// Formats `src`, checks the result is a fixed point, and returns it.
    fn fmt(src: &str) -> String {
        let once = format_source(src, "test.aic").unwrap_or_else(|err| panic!("{err}"));
        let twice = format_source(&once, "test.aic").unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(once, twice, "formatting is not idempotent");
        once
    }

    #[test]
    fn index_expressions_and_list_literals_round_trip() {
        let src = "import std.vec;\n\nfn f() -> Int {\n    let v = [[1, 2], [3]];\n    let empty: Vec[Int] = [];\n    v[1][0] + empty.len()\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn prefix_operators_before_postfix_operators_keep_parens() {
        let src = "fn f(x: Int, o: Option[Int]) -> Option[Int] {\n    let a = (-1).checked_to_u32();\n    let b = (-x).saturating_to_u8();\n    let c = (-2.5).saturating_to_int();\n    let d = -x.wrapping_to_u8();\n    let e = (x as Int64).wrapping_to_int();\n    o\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn raw_and_multiline_strings_round_trip() {
        let src = "fn f(n: Int) -> String {\n    let path = r\"C:\\dir\";\n    let quote = r#\"say \"hi\"\"#;\n    let poem = \"\"\"\n        one\n        two\n        \"\"\";\n    path + quote + poem + f\"{n}\"\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn f_strings_with_quotes_in_their_expressions_round_trip() {
        let src = "fn f(n: Int) -> String {\n    let a = f\"[{pad(\"-\", n)}] {pad(\\\"}\\\", 3)} {'\"'}\";\n    $\"{f\"{a}\"} {f\\\"{a}\\\"}\" + f\"{\"x\"}\"\n}\n";
        assert_eq!(fmt(src), src);
        // Without the text of the source, each string has plain quotes.
        let (program, diagnostics) = parse(src, "main.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let written = format_program(&build(&program.expect("program")));
        assert_eq!(written, src.replace("\\\"", "\"").replace('$', "f"));
    }

    #[test]
    fn tuple_and_unit_structs_round_trip() {
        let src = "struct Meters(Int);\n\npub struct Pair[T](T, pub T);\n\nstruct Origin;\n\nfn f(p: Pair[Int], o: Origin) -> Int {\n    let m = Meters(2);\n    let z = Origin;\n    match p {\n        Pair(a, b) => a + b + m.0,\n    }\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn newtypes_and_their_patterns_round_trip() {
        assert_formats_to(
            "pub newtype UserId=Int;\nnewtype Id[T:Eq] = pub(crate) (T,Int);\nfn f(u: UserId, t: Two) -> Int { let UserId(n)=u; let Two(a, UserId(b)): Two = t; let UserId(_) = u; let P{ id: UserId(c), .. } = g(); let whole @ UserId(d) = u; let mut all @ Two(x, y) = t; let mut id @ UserId(_) = u; let Some(e) = h() else { return 1; }; n }",
            "pub newtype UserId = Int;\n\nnewtype Id[T: Eq] = pub(crate) (T, Int);\n\nfn f(u: UserId, t: Two) -> Int {\n    let UserId(n) = u;\n    let Two(a, UserId(b)): Two = t;\n    let UserId(_) = u;\n    let P { id: UserId(c), .. } = g();\n    let whole @ UserId(d) = u;\n    let mut all @ Two(x, y) = t;\n    let mut id @ UserId(_) = u;\n    let Some(e) = h() else {\n        return 1;\n    };\n    n\n}\n",
        );
    }

    #[test]
    fn types_with_a_condition_round_trip() {
        assert_formats_to(
            "type Port=Int where 1<=self&&(self<=9);\npub newtype Id[T] = pub Int where self>0||f(self);\ntype Name = String where self!=\"\";\nfn f(p: Port) -> Int { p }",
            "type Port = Int where 1 <= self && self <= 9;\n\npub newtype Id[T] = pub Int where self > 0 || f(self);\n\ntype Name = String where self != \"\";\n\nfn f(p: Port) -> Int {\n    p\n}\n",
        );
    }

    #[test]
    fn explicit_type_arguments_round_trip() {
        let src = "fn f(o: Option[Int]) -> Int {\n    let a = make::[Int]();\n    let b = pair::[Int, Vec[Bool]](1, v);\n    let c = o.map_or::[Int, Int](0, |x| x);\n    let d = Some::[Int](3);\n    a + c\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn closures_without_return_annotations_round_trip() {
        // `(h.f)(4)` and `h.f(4)` are the same call; the parens are not kept.
        let src = "fn f(h: Holder, g: Fn(Int, Bool) -> Fn(Int) -> Int) -> Int {\n    let a = |x: Int| -> Int {\n        x + 1\n    };\n    let b = |x| x * 2;\n    let c = |n: Int| {\n        let m = n + 1;\n        m * 2\n    };\n    let d = (|x: Int| x + 1)(41);\n    a(1) + b(2) + c(3) + d + h.f(4)\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn ranges_and_new_patterns_round_trip() {
        let src = "fn f(n: Int, v: Vec[Int], x: Float64) -> Int {\n    let r = n + 1..n * 2;\n    let s = v[2..];\n    let t = v[..=3];\n    let w = v[..];\n    for i in 0..=n {\n        print_int(i);\n    };\n    for j in 1..n {\n        print_int(j);\n    };\n    for ch in 'a'..='z' {\n        print_char(ch);\n    };\n    for b in 0u8..255u8 {\n        print_byte(b);\n    };\n    let c = match x {\n        -1.5 => 1,\n        _ => 0,\n    };\n    match n {\n        -5..=-1 => 1,\n        0..10 => 2,\n        big @ 100.. => big,\n        ..=-6 => 4,\n        -7 => 5,\n        _ => 0,\n    }\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn loop_labels_round_trip() {
        let src = "fn f(o: Option[Int]) -> Int {\n    'rows: for r in 0..3 {\n        'cols: while r > 0 {\n            continue 'rows;\n        };\n    };\n    'w: while let Some(x) = o {\n        break 'w;\n    };\n    'l: loop {\n        break 'l 7;\n    }\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn block_comments_and_new_literals_round_trip() {
        let src = "/* Header block\n   over two lines */\nfn f() -> Int {\n    /* before the binding */\n    let mask = 0b1010_0101;\n    let big = 1_000_000;\n    // line comment\n    mask + big + 0o17 + 0xFF_FF\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn casts_round_trip() {
        let src = "fn f(x: Int32, y: UInt8) -> Float64 {\n    let a = -x as Int64;\n    let b = y as Int * 2;\n    let c = (x as Int64) as Float64;\n    let d = -(x as Int64);\n    let e = x.checked_to_u8();\n    (a + d) as Float64 + c + b.to_f64()\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn self_types_round_trip() {
        let src = "impl Id {\n    fn next(self, other: Self) -> Self {\n        let Self { n } = other;\n        let all: Vec[Self] = [Self::make(n), Self {n: n}, Id {n: 1}];\n        match self {\n            Self { n: 0 } => other,\n            _ => Self(n),\n        }\n    }\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn pattern_lets_keep_their_sugar() {
        let src = "struct P {\n    x: Int,\n    y: (Int, Int),\n}\n\nfn f(o: Option[Int], p: P) -> Int {\n    // destructure\n    let P { x, y: (a, _) } = p;\n    let Some(v) = o else {\n        return a;\n    };\n    if let Some(w) = o {\n        return w;\n    } else if let None = o {\n        return 0;\n    };\n    while let Some(k) = o {\n        break;\n    };\n    v + x\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn place_assignments_and_mutable_receivers_round_trip() {
        let src = "struct C {\n    n: Int,\n    t: (Int, Int),\n}\n\nimpl C {\n    fn bump(&mut self, by: Int) -> () {\n        // keep this note\n        self.n = self.n + by;\n        self.t.1 = by;\n    }\n}\n\nfn f(items: Vec[C], i: Int) -> Vec[C] {\n    let mut v = items;\n    v[i + 1].t.0 = 2;\n    v\n}\n";
        let formatted = fmt(src);
        assert_eq!(formatted, src);
        // Without source text the receiver form still survives.
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let from_ir = format_program(&build(&program.expect("program")));
        assert!(
            from_ir.contains("fn bump(&mut self, by: Int) -> ()"),
            "{from_ir}"
        );
        assert!(from_ir.contains("v[i + 1].t.0 = 2;"), "{from_ir}");
        assert!(!from_ir.contains("$place_index"), "{from_ir}");
    }

    fn comment_texts(src: &str) -> Vec<String> {
        let (_, comments, _) = lex_with_comments(src, "test.aic");
        comments.into_iter().map(|comment| comment.text).collect()
    }

    #[test]
    fn return_expressions_round_trip() {
        let src = "fn f(x: Option[Int]) -> Int {\n    let a = match x { Some(v) => v, None => return 0 };\n    if a > 1 { a } else { return }\n}\n";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let formatted = format_program(&build(&program.expect("program")));
        assert!(formatted.contains("None => return 0"), "{formatted}");
        assert!(
            formatted.contains("return\n") || formatted.contains("return }"),
            "{formatted}"
        );
        let (reparsed, diagnostics) = parse(&formatted, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}\n{formatted}");
        assert_eq!(
            format_program(&build(&reparsed.expect("program"))),
            formatted
        );
    }

    #[test]
    fn deterministic_formatting() {
        let src = "import std.io;\nfn main()->Int effects{io}{print_int(1);0}";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty());
        let ir = build(&program.expect("program"));
        let a = format_program(&ir);
        let b = format_program(&ir);
        assert_eq!(a, b);
    }

    #[test]
    fn canonicalizes_uint_alias_to_usize_in_formatted_types() {
        let src = r#"
type Counter = UInt;

fn bump(index: USize, delta: UInt, signed: ISize) -> UInt {
    let _index: USize = index;
    let _delta: UInt = delta;
    let _signed: ISize = signed;
    delta
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diagnostics={diagnostics:#?}");
        let ir = build(&program.expect("program"));
        let formatted = format_program(&ir);
        assert!(formatted.contains("ISize"), "formatted={formatted}");
        assert!(formatted.contains("USize"), "formatted={formatted}");
        assert!(!formatted.contains("UInt"), "formatted={formatted}");
    }

    #[test]
    fn canonicalizes_float_alias_to_float64_in_formatted_types() {
        let src = r#"
type Scalar = Float;

fn choose(a: Float32, b: Float64, c: Float) -> Float {
    let _alias: Float = c;
    b
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diagnostics={diagnostics:#?}");
        let ir = build(&program.expect("program"));
        let formatted = format_program(&ir);
        assert!(formatted.contains("Float32"), "formatted={formatted}");
        assert!(formatted.contains("Float64"), "formatted={formatted}");
        assert!(!formatted.contains("= Float;"), "formatted={formatted}");
        assert!(!formatted.contains(": Float ="), "formatted={formatted}");
        assert!(!formatted.contains("-> Float {"), "formatted={formatted}");
    }

    #[test]
    fn preserves_typed_float_suffixes_in_formatted_output() {
        let src = r#"
fn main() -> Float {
    let a: Float32 = 1.25f32;
    let b: Float64 = 2.5f64;
    a + b
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diagnostics={diagnostics:#?}");
        let ir = build(&program.expect("program"));
        let formatted_once = format_program(&ir);
        assert!(
            formatted_once.contains("1.25f32"),
            "formatted={formatted_once}"
        );
        assert!(
            formatted_once.contains("2.5f64"),
            "formatted={formatted_once}"
        );
        assert!(
            formatted_once.contains("-> Float64"),
            "formatted={formatted_once}"
        );

        let (reparsed, reparsed_diags) = parse(&formatted_once, "formatted.aic");
        assert!(
            reparsed_diags.is_empty(),
            "reparse diagnostics={reparsed_diags:#?}\nformatted={formatted_once}"
        );
        let reformatted = format_program(&build(&reparsed.expect("program")));
        assert_eq!(formatted_once, reformatted);
    }

    #[test]
    fn formats_attributes_stably() {
        let src = r#"
#[ derive( Eq,Debug ) ]
#[must_end(rename)]
struct User {
    #[note(short)]
    name: String,
}

#[property(iterations=8)]
fn show_user(#[from("id")] id: String) -> Int {
    id;
    0
}
"#;
        // Nothing reads `note` and `from`, but the formatter keeps them.
        let parsed = |source: &str| {
            let (program, diagnostics) = parse(source, "test.aic");
            let codes = diagnostics.iter().map(|diag| diag.code.as_str());
            assert_eq!(codes.collect::<Vec<_>>(), ["E1376"; 2], "{diagnostics:#?}");
            format_program(&build(&program.expect("program")))
        };
        let formatted = parsed(src);
        for attribute in [
            "#[derive(Eq, Debug)]\n#[must_end(rename)]\nstruct User",
            "    #[note(short)]\n    name: String",
            "#[property(iterations = 8)]\nfn show_user(#[from(\"id\")] id: String)",
        ] {
            assert!(formatted.contains(attribute), "{attribute}: {formatted}");
        }
        assert_eq!(parsed(&formatted), formatted);
    }

    #[test]
    fn formats_nested_if_and_match_with_block_indentation() {
        let src = r#"module sample.main;

import std.io;

fn maybe_even(x: Int) -> Option[Int] {
    if x % 2 == 0 {
    Some(x)
} else {
    None()
}
}

fn main() -> Int effects { io } capabilities { io } {
    let v = maybe_even(10);
    let out = match v {
    Some(n) => n,
    None => 0,
};
    print_int(out);
    0
}
"#;
        let expected = r#"module sample.main;

import std.io;

fn maybe_even(x: Int) -> Option[Int] {
    if x % 2 == 0 {
        Some(x)
    } else {
        None
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let v = maybe_even(10);
    let out = match v {
        Some(n) => n,
        None => 0,
    };
    print_int(out);
    0
}
"#;

        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diagnostics={diagnostics:#?}");
        let ir = build(&program.expect("program"));
        assert_eq!(format_program(&ir), expected);
    }

    #[test]
    fn string_literal_escaping_is_valid_and_stable_for_exprs_and_patterns() {
        let src = r#"
fn classify(s: String) -> Int {
    match s {
        "\n\t\r\0\u{1}\u{7f}\"\\" => 1,
        _ => 0,
    }
}

fn main() -> Int {
    let value = "\n\t\r\0\u{1}\u{7f}\"\\";
    classify(value)
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diagnostics={diagnostics:#?}");
        let ir = build(&program.expect("program"));
        let formatted = format_program(&ir);

        assert!(
            formatted.contains("\"\\n\\t\\r\\0\\u{1}\\u{7F}\\\"\\\\\""),
            "formatted={formatted}"
        );

        let (reparsed, reparsed_diags) = parse(&formatted, "formatted.aic");
        assert!(
            reparsed_diags.is_empty(),
            "reparse diagnostics={reparsed_diags:#?}\nformatted={formatted}"
        );
        let reformatted = format_program(&build(&reparsed.expect("program")));
        assert_eq!(formatted, reformatted);
    }

    #[test]
    fn unicode_string_and_template_literals_roundtrip_with_control_escapes() {
        let src = r#"
fn main(name: String) -> String {
    let literal = "é🙂\u{10FFFF}\n\t\u{202F}";
    f"hi {name} {literal} é🙂\n\t"
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diagnostics={diagnostics:#?}");
        let ir = build(&program.expect("program"));
        let formatted = format_program(&ir);

        assert!(formatted.contains("é🙂"), "formatted={formatted}");
        assert!(
            formatted.contains("\\u{10FFFF}") || formatted.contains("\u{10FFFF}"),
            "formatted={formatted}"
        );
        assert!(formatted.contains("\\n\\t"), "formatted={formatted}");

        let (reparsed, reparsed_diags) = parse(&formatted, "formatted.aic");
        assert!(
            reparsed_diags.is_empty(),
            "reparse diagnostics={reparsed_diags:#?}\nformatted={formatted}"
        );
        let reformatted = format_program(&build(&reparsed.expect("program")));
        assert_eq!(formatted, reformatted);
    }

    #[test]
    fn template_literal_formatting_is_valid_and_stable() {
        let src = r#"
fn main(name: String) -> String {
    f"left \{literal\} {name} right"
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diagnostics={diagnostics:#?}");
        let ir = build(&program.expect("program"));
        let formatted = format_program(&ir);

        assert!(
            formatted.contains("f\"left {{literal}} {name} right\""),
            "formatted={formatted}"
        );

        let (reparsed, reparsed_diags) = parse(&formatted, "formatted.aic");
        assert!(
            reparsed_diags.is_empty(),
            "reparse diagnostics={reparsed_diags:#?}\nformatted={formatted}"
        );
        let reformatted = format_program(&build(&reparsed.expect("program")));
        assert_eq!(formatted, reformatted);
    }

    #[test]
    fn keeps_comment_before_first_item() {
        let src = "// keep me\nfn plus_one(x: Int) -> Int {\n    x + 1\n}\n\nfn main() -> Int {\n    plus_one(1)\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn typed_holes_print_as_underscore() {
        let src =
            "struct Box {\n    v: Vec[_],\n}\n\nfn plus_one(x: _) -> _ { let y: _ = x + 1; y }\n";
        let expected = "struct Box {\n    v: Vec[_],\n}\n\nfn plus_one(x: _) -> _ {\n    let y: _ = x + 1;\n    y\n}\n";
        assert_eq!(fmt(src), expected);

        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diagnostics={diagnostics:#?}");
        let printed = format_program(&build(&program.expect("program")));
        assert!(!printed.contains("<?>"), "printed={printed}");
        assert_eq!(printed, expected);
    }

    #[test]
    fn keeps_comments_around_and_inside_items() {
        let src = r#"// file header

// second paragraph
module demo.comments; // module note

/// Doc comment.
#[derive(Eq)]
// between attribute and item
pub struct Point { // open brace note
    // leading x
    pub x: Int, // trailing x

    y: Int = 0x10, // hex default
    // dangling field comment
}

enum Shape {
    // leading circle
    Circle(Int), // trailing circle
    Square,
    // dangling variant comment
}

trait Area {
    // method doc
    fn area(self: Self) -> Int; // trailing signature
}

trait Marker {
    // no methods yet
}

impl Point {
    // constructor
    fn new(x: Int) -> Point {
        Point {x: x, y: 0}
    }

    fn get(&self) -> Int { // body brace note
        self.x
    }
    // dangling method comment
}
// end of file
"#;
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn keeps_comments_in_statements_and_match_arms() {
        let src = r#"fn classify(n: Int) -> Int {
    // leading match
    let r = match n { // match brace note
        // arm leading
        0 => 10, // arm trailing
        1 => 0xFF,
        // guarded arm
        _ => if n > 5 {
            // inside arm block
            n
        } else {
            0
        },
        // dangling arm comment
    }; // statement trailing

    // after a blank line
    let (a, _) = (1, 2); // tuple let
    for i in 0..3 {
        // range body
        r = r + i;
    };
    if a == 1 {
        r
    } else if a == 2 {
        // else-if body
        r + 1
    } else {
        r + 2
    } // tail trailing
    // dangling block comment
}
"#;
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn import_comments_move_with_sorted_imports() {
        let src = "// about io\nimport std.io; // io note\n// about bytes\nimport std.bytes;\n\nfn main() -> Int {\n    0\n}\n";
        let expected = "// about bytes\nimport std.bytes;\n// about io\nimport std.io; // io note\n\nfn main() -> Int {\n    0\n}\n";
        assert_eq!(fmt(src), expected);
    }

    #[test]
    fn comments_inside_collapsed_lines_move_above_them() {
        let src = r#"fn f(x: Int, // after x
    y: Int) -> Int {
    let z = add(x, // inside call
        y);
    let w = if x > 0 // in condition
    {
        1
    } else {
        2
    };
    z + w
}
"#;
        let expected = r#"fn f(
    x: Int, // after x
    y: Int,
) -> Int {
    let z = add(
        x, // inside call
        y,
    );
    // in condition
    let w = if x > 0 {
        1
    } else {
        2
    };
    z + w
}
"#;
        assert_eq!(fmt(src), expected);
    }

    #[test]
    fn parentheses_that_show_the_order_of_operators_stay() {
        let program = |value: &str| format!("fn f() -> () {{\n    let x = {value};\n}}\n");
        for value in [
            "(a && b) || (c && x > 1.0)",
            "(1 & 2) | 3",
            "1 | (2 ^ 3)",
            "(1 << 2) + 3",
            "1 << (2 + 3)",
            "(a & 1) == 0",
            // The formatter adds none.
            "a && b || c && x > 1.0",
            "1 & 2 | 3",
            "a & 1 == 0",
        ] {
            assert_eq!(fmt(&program(value)), program(value));
        }
        for (value, expected) in [
            ("((a && b)) || c", "(a && b) || c"),
            ("(a + b) + c", "a + b + c"),
            ("(a * b) + c", "a * b + c"),
            ("(1 & 2) & 3", "1 & 2 & 3"),
            ("(a) || (b)", "a || b"),
            ("(a > b) && (c)", "a > b && c"),
        ] {
            assert_eq!(fmt(&program(value)), program(expected));
        }
    }

    #[test]
    fn default_bodies_of_a_trait_keep_their_comments() {
        let src = r#"trait Shape[T] {
    // the only one that a type has to write
    fn area(self: T) -> Int; // area
    // both sides
    #[no_share]
    pub fn twice(self: T) -> Int { // open
        // first
        let a = self.area(); // a

        a * 2 // tail
        // last
    } // twice
    async fn wait(&self) -> () effects { io } capabilities { io } {
    }
    // end of the trait
}
"#;
        assert_eq!(fmt(src), src);
        let short = "trait Shape[T] { fn one(self: T) -> Int {1} fn two(self: T) -> Int; }";
        let expected = "trait Shape[T] {\n    fn one(self: T) -> Int {\n        1\n    }\n    \
                        fn two(self: T) -> Int;\n}\n";
        assert_eq!(fmt(short), expected);
    }

    #[test]
    fn collapses_blank_lines_and_keeps_comment_paragraphs() {
        let src = "fn main() -> Int {\n    let a = 1;\n\n\n    // first\n\n    // second\n    let b = 2;\n    a + b\n}\n";
        let expected = "fn main() -> Int {\n    let a = 1;\n\n    // first\n\n    // second\n    let b = 2;\n    a + b\n}\n";
        assert_eq!(fmt(src), expected);
    }

    #[test]
    fn keeps_comment_in_empty_block_and_at_end_of_file() {
        let src = "fn empty() -> () {\n    // nothing here\n}\n\nfn last() -> Int { 0 } // last note\n// no newline at end";
        let expected = "fn empty() -> () {\n    // nothing here\n}\n\nfn last() -> Int {\n    0\n} // last note\n// no newline at end\n";
        assert_eq!(fmt(src), expected);
    }

    #[test]
    fn comment_like_text_in_strings_is_not_a_comment() {
        let src = "fn main() -> String {\n    let url = \"http://example.com\"; // real comment\n    url\n}\n";
        let formatted = fmt(src);
        assert_eq!(formatted, src);
        assert_eq!(comment_texts(&formatted), vec!["// real comment"]);
    }

    #[test]
    fn handles_crlf_line_endings() {
        let src = "// crlf\r\nfn main() -> Int {\r\n    // inner\r\n    0 // tail\r\n}\r\n";
        assert_eq!(
            fmt(src),
            "// crlf\nfn main() -> Int {\n    // inner\n    0 // tail\n}\n"
        );
    }

    #[test]
    fn a_reference_to_a_reference_keeps_its_parens() {
        let src = "fn f(a: Int) -> Int {\n    let b = &(&(&a));\n    let c = &mut &a;\n    g(&(a && b))\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn a_star_before_a_box_keeps_its_parens() {
        let src = r#"fn f(b: Box[Node]) -> Int {
    let mut c = b;
    *c = Node {v: -*b.v, next: *(*b).next};
    (*c).v += 2 * *b.v;
    (**c.next).kids[0] = 1;
    if (*c).v > 0 {
        *c = *b;
    };
    -(*c).v
}
"#;
        assert_eq!(fmt(src), src);
        assert_eq!(
            fmt("fn f() -> Int { (*(b)) + (*(b.x)) * (*((*b).y)) }"),
            "fn f() -> Int {\n    *b + *b.x * *(*b).y\n}\n"
        );
    }

    #[test]
    fn preserves_syntax_the_ir_lowers_away() {
        let src = r#"pub(crate) struct Config {
    pub host: String = "0.0.0.0",
    port: Int = 8080,
}

pub trait Fetch {
    async fn get(self: Self) -> Int;
}

impl Config {
    pub async fn port(&mut self) -> Int {
        let mask = 0xFF;
        let (left, (_, right)) = (1, (2, 3));
        for value in range(0, 4) {
            left = left + value;
        };
        let banner = $"port={mask} \u{301}";
        let plain = f"left \{literal\} right";
        mask
    }
}
"#;
        let formatted = fmt(src);
        assert_eq!(formatted, src);
        assert!(
            !formatted.contains("Config::default"),
            "formatted={formatted}"
        );
    }

    #[test]
    fn format_program_without_source_prints_lowered_syntax() {
        let src = "pub struct P {\n    pub x: Int = 1,\n}\n\nfn f(t: (Int, Int)) -> Int {\n    let (_, a) = t;\n    for v in range(0, 2) {\n        a = a + v;\n    };\n    if a == 1 {\n        1\n    } else if a == 2 {\n        2\n    } else {\n        3\n    }\n}\n";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diagnostics={diagnostics:#?}");
        let printed = format_program(&build(&program.expect("program")));
        assert_eq!(printed, src);
    }

    #[test]
    fn total_modifier_round_trips() {
        let src = "total fn clamp(x: Int) -> Int {\n    x\n}\n\nimpl Point {\n    total fn norm(self: Point) -> Int {\n        self.x\n    }\n}\n\nstruct Point {\n    x: Int,\n}\n";
        let printed = format_source(src, "test.aic").expect("format");
        assert!(
            printed.contains("total fn clamp(x: Int) -> Int {"),
            "{printed}"
        );
        assert!(
            printed.contains("    total fn norm(self: Point) -> Int {"),
            "{printed}"
        );
        assert_eq!(
            format_source(&printed, "test.aic").expect("format"),
            printed
        );
    }

    #[test]
    fn format_source_reports_parse_errors() {
        match format_source("fn main( -> Int { 0 }", "test.aic") {
            Err(FormatError::Diagnostics(diagnostics)) => assert!(!diagnostics.is_empty()),
            other => panic!("expected diagnostics, got {other:?}"),
        }
    }

    #[test]
    fn verification_rejects_lost_comments_changed_programs_and_bad_syntax() {
        let src = "// note\nfn main() -> Int {\n    1\n}\n";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty());
        let program = program.expect("program");
        let (_, comments, _) = lex_with_comments(src, "test.aic");

        assert!(verify_formatted(&program, src, &comments, src, "test.aic").is_ok());
        let reworded = "// note\nfn main() -> Int {\n    1\n}\n// extra\n";
        let without_comment = "fn main() -> Int {\n    1\n}\n";
        let changed = "// note\nfn main() -> Int {\n    2\n}\n";
        let made_public = "// note\npub fn main() -> Int {\n    1\n}\n";
        let broken = "// note\nfn main() -> Int {\n";
        for bad in [reworded, without_comment, changed, made_public, broken] {
            match verify_formatted(&program, src, &comments, bad, "test.aic") {
                Err(FormatError::Verification(_)) => {}
                other => panic!("expected verification failure for {bad:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn verification_rejects_respelled_literals() {
        let src = "fn main() -> Int {\n    0x10\n}\n";
        let (program, _) = parse(src, "test.aic");
        let program = program.expect("program");
        let respelled = "fn main() -> Int {\n    16\n}\n";
        match verify_formatted(&program, src, &[], respelled, "test.aic") {
            Err(FormatError::Verification(message)) => {
                assert!(message.contains("0x10"), "{message}")
            }
            other => panic!("expected verification failure, got {other:?}"),
        }
    }

    #[test]
    fn comment_between_nested_blocks_stays_between_the_arguments() {
        let src = "fn main() -> Int {\n    let r = pair(if a { 1 } else { 2 }, // second arg\n        |x| -> Int { x + 1 });\n    r\n}\n";
        let out = fmt(src);
        assert_eq!(
            out,
            "fn main() -> Int {\n    let r = pair(\n        if a {\n            1\n        } else {\n            2\n        }, // second arg\n        |x| -> Int {\n            x + 1\n        },\n    );\n    r\n}\n"
        );
    }

    #[test]
    fn hoisted_comment_gets_no_blank_line_from_code_above_it() {
        let src = "fn main() -> Int {\n    let a = 1;\n    let z = (\n        a\n\n        // c\n        + a);\n    z\n}\n";
        let out = fmt(src);
        assert_eq!(
            out,
            "fn main() -> Int {\n    let a = 1;\n    // c\n    let z = a + a;\n    z\n}\n"
        );
    }

    #[test]
    fn attribute_literals_keep_source_spelling() {
        let src = "#[property(iterations = 0x2_0)]\nfn holds(n: Int) -> () {\n    ()\n}\n";
        assert_eq!(fmt(src), src);
    }

    #[test]
    fn prefix_and_postfix_operands_keep_parentheses() {
        let src = "fn f(a: Int, b: Int) -> Int {\n    let n = -(a + b);\n    let r = &(a * b);\n    let v = (a * b).v;\n    (a + b).len()\n}\n";
        assert_eq!(fmt(src), src);
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diagnostics={diagnostics:#?}");
        assert_eq!(format_program(&build(&program.expect("program"))), src);
    }

    #[test]
    fn verification_accepts_documented_canonicalizations() {
        let src = "import std.io;\nimport std.bytes;\n\nfn keep[T](value: T) -> T where T: Eq {\n    value\n}\n\nfn main(n: UInt) -> Float effects { io, io } {\n    1.0\n}\n";
        let formatted = fmt(src);
        assert!(
            formatted.contains("import std.bytes;\nimport std.io;"),
            "{formatted}"
        );
        assert!(
            formatted.contains("fn keep[T: Eq](value: T) -> T {"),
            "{formatted}"
        );
        assert!(
            formatted.contains("fn main(n: UInt) -> Float effects { io } {"),
            "{formatted}"
        );
    }

    #[test]
    fn a_type_keeps_the_name_of_the_source() {
        for name in ["Float", "Float64", "UInt", "USize"] {
            let src = "trait Source {
    type Item;
    fn next(self) -> Float;
}
impl Source[P] {
    type Item = Float;
    fn next(self) -> Float { self.x }
}
impl Eq[Float] {}
type Row = Vec[Float];
type Small = Float where self < 10;
newtype Meters = Float;
const ONE: Float = 1.5;
struct P { x: Float, all: Map[String, (Float, Vec[Float])] }
enum E { A(Float), B(Option[Float]) }
fn g[T: Source[Item = Float]](a: Float, f: Fn(Float) -> Float) -> Result[Float, Ref[Float]] {
    let b: Float = a as Float;
    let c = -1.5 as Float + 2.0;
    let d = |x: Float| -> Float { x };
    let e = vec.new_vec::[Float]();
    let h = (a as Int) as Float as Float;
    Ok(f(b))
}
"
            .replace("Float", name);
            let formatted = fmt(&src);
            let words = |text: &str| {
                let mut words = text.split(|it: char| !it.is_alphanumeric());
                let words = words.by_ref().filter(|it| *it == name);
                words.count()
            };
            assert_eq!(words(&formatted), words(&src), "{formatted}");
            assert_eq!(fmt(&formatted), formatted);
            assert!(formatted.contains(&format!("a as {name};")), "{formatted}");
            assert!(
                formatted.contains(&format!("-1.5 as {name} + 2.0")),
                "{formatted}"
            );
        }
    }

    #[test]
    fn discards_round_trip() {
        let src = "fn f(n: Int, v: Vec[Int]) -> Int {\n    let _ = n;\n    let _: Int = n + 1;\n    for _ in 0..n {\n        tick();\n    };\n    for _ in 0..=n {\n        tick();\n    };\n    for _ in v {\n        tick();\n    };\n    'outer: for _ in v.iter() {\n        let _ = tick();\n    };\n    n\n}\n";
        assert_eq!(fmt(src), src);
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diagnostics={diagnostics:#?}");
        assert_eq!(format_program(&build(&program.expect("program"))), src);
    }

    /// Formats `src` with and without its source text; both must give
    /// `expected`, which must parse back to the same program.
    fn assert_formats_to(src: &str, expected: &str) {
        assert_eq!(fmt(src), expected);
        assert_eq!(fmt(expected), expected);
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diagnostics={diagnostics:#?}");
        assert_eq!(format_program(&build(&program.expect("program"))), expected);
    }

    #[test]
    fn heads_with_empty_blocks_and_struct_literals_round_trip() {
        assert_formats_to(
            "struct A(pub (Int, Int), pub(crate) (Int, Int), pub ());\nstruct F { on: Bool = true } invariant (F {}).on\nfn f(x: Bool, y: Option[Int]) -> Int requires x ensures (F {}).on { if x {} else if (x) {} while x {} match (F {}) { F { on } => {} } for i in 0..n {} for i in (F { on: x }).items {} if let Some(a) = y {} while let Some(a) = y {} if (F {}) == g(F {}) && !(F {} == h) {} if ({ x }) {} if (|| x)() {} if F { on: x }.on {} 0 }",
            "struct A(pub (Int, Int), pub(crate) (Int, Int), pub ());\n\nstruct F {\n    on: Bool = true,\n} invariant (F {}).on\n\nfn f(x: Bool, y: Option[Int]) -> Int requires x ensures (F {}).on {\n    if x {\n    } else if x {\n    };\n    while x {\n    };\n    match (F {}) {\n        F { on } => {\n        },\n    };\n    for i in 0..n {\n    };\n    for i in (F {on: x}).items {\n    };\n    if let Some(a) = y {\n    };\n    while let Some(a) = y {\n    };\n    if (F {}) == g(F {}) && !(F {} == h) {\n    };\n    if ({\n        x\n    }) {\n    };\n    if (|| x)() {\n    };\n    if (F {on: x}).on {\n    };\n    0\n}\n",
        );
    }

    #[test]
    fn braces_in_assignment_indexes_round_trip() {
        assert_formats_to(
            "fn f() -> Int { let mut v = w; v[{0}] = 2; v[{0}].x[{ let i = 1; i }] += 1; v[At {}.i] = 3; 0 }",
            "fn f() -> Int {\n    let mut v = w;\n    v[{\n        0\n    }] = 2;\n    v[{\n        0\n    }].x[{\n        let i = 1;\n        i\n    }] += 1;\n    v[At {}.i] = 3;\n    0\n}\n",
        );
        // A comment inside the index block stays there.
        let src = "fn f() -> Int {\n    let mut v = w;\n    // above\n    v[{\n        // the first one\n        0\n    }] = 2; // after\n    0\n}\n";
        assert_eq!(fmt(src), src);
    }
}
