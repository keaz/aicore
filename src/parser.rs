use std::cell::Cell;
use std::collections::BTreeSet;

use crate::allocation_limit::{ALLOCATION_LIMIT, WRONG_LIMIT};
use crate::ast::*;
use crate::cost::contracts::{CONTRACTS, MISPLACED};
use crate::derive::{self, DERIVE};
use crate::diagnostics::{Confidence, Diagnostic, SuggestedFix};
use crate::field_names::{self, NAME};
use crate::lexer::{
    end_of_expression, is_wrong_name, keep_first_error_of_names, lex, lex_template_expression,
    template_text_start, FloatLiteralSuffixToken, IntLiteralSuffixToken, IntLiteralToken, Token,
    TokenKind,
};
use crate::ownership::{MUST_END, NO_SHARE};
use crate::panic_setting::{self, MAY_PANIC, WRONG_MAY_PANIC};
use crate::program_tests::is_test;
use crate::span::Span;
use crate::suggest;
use crate::unstable::UNSTABLE;

mod clauses;
mod effects;
mod foreign_forms;
mod levels;
mod macros;
mod newtypes;

use levels::{Levels, TooDeep};
pub use levels::{MOST_BLOCK_LEVELS, MOST_LEVELS, MOST_LOOP_LEVELS, MOST_TYPE_LEVELS};

const TUPLE_INTERNAL_NAME: &str = "Tuple";
/// Prefix of the temporary of a destructured tuple pattern in `let`.
pub const TUPLE_LET_TMP_PREFIX: &str = "__tuple_let_";
/// Prefix of the temporary of a destructured struct pattern in `let`; the
/// struct name follows `__` (`__struct_let_0__Point`).
pub const STRUCT_LET_TMP_PREFIX: &str = "__struct_let_";

/// Whether `name` is the temporary a destructuring `let` binds its value to.
pub fn is_destructured_temporary(name: &str) -> bool {
    [
        TUPLE_LET_TMP_PREFIX,
        STRUCT_LET_TMP_PREFIX,
        crate::ast::LET_ELSE_TMP_PREFIX,
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

/// The operator of an assignment token: `Some(None)` for `=`,
/// `Some(Some(op))` for a compound operator, `None` for anything else.
fn assignment_operator(kind: &TokenKind) -> Option<Option<BinOp>> {
    let op = match kind {
        TokenKind::Eq => return Some(None),
        TokenKind::PlusEq => BinOp::Add,
        TokenKind::MinusEq => BinOp::Sub,
        TokenKind::StarEq => BinOp::Mul,
        TokenKind::SlashEq => BinOp::Div,
        TokenKind::PercentEq => BinOp::Mod,
        TokenKind::AmpEq => BinOp::BitAnd,
        TokenKind::PipeEq => BinOp::BitOr,
        TokenKind::CaretEq => BinOp::BitXor,
        TokenKind::LShiftEq => BinOp::Shl,
        TokenKind::RShiftEq => BinOp::Shr,
        TokenKind::URShiftEq => BinOp::Ushr,
        _ => return None,
    };
    Some(Some(op))
}

/// The first sub-pattern that does not match every value: a literal or an
/// or-pattern. Tuples and structs are irrefutable when their parts are. `Meters(x)` is
/// one form of an enum or the only form of a struct, which the type checker knows.
fn first_refutable_pattern(pattern: &Pattern) -> Option<&Pattern> {
    match &pattern.kind {
        PatternKind::Wildcard | PatternKind::Var(_) => None,
        PatternKind::Variant { args, .. } => args.iter().find_map(first_refutable_pattern),
        PatternKind::Struct { fields, .. } => fields
            .iter()
            .find_map(|field| first_refutable_pattern(&field.pattern)),
        PatternKind::Binding { pattern, .. } => first_refutable_pattern(pattern),
        _ => Some(pattern),
    }
}

/// Whether a pattern of names, tuples and structs also has a `Meters(x)` in it.
fn has_variant_or_tuple_struct(pattern: &Pattern) -> bool {
    match &pattern.kind {
        PatternKind::Variant { name, args } => {
            name != TUPLE_INTERNAL_NAME || args.iter().any(has_variant_or_tuple_struct)
        }
        PatternKind::Struct { fields, .. } => fields
            .iter()
            .any(|field| has_variant_or_tuple_struct(&field.pattern)),
        PatternKind::Binding { pattern, .. } => has_variant_or_tuple_struct(pattern),
        _ => false,
    }
}

/// Names bound by `pattern`, in source order.
pub(crate) fn collect_pattern_binding_names(pattern: &Pattern, out: &mut Vec<String>) {
    match &pattern.kind {
        PatternKind::Var(name) => out.push(name.clone()),
        PatternKind::Variant { args, .. } => {
            for arg in args {
                collect_pattern_binding_names(arg, out);
            }
        }
        PatternKind::Struct { fields, .. } => {
            for field in fields {
                collect_pattern_binding_names(&field.pattern, out);
            }
        }
        PatternKind::Or { patterns } => {
            if let Some(first) = patterns.first() {
                collect_pattern_binding_names(first, out);
            }
        }
        PatternKind::Binding { name, pattern } => {
            out.push(name.clone());
            collect_pattern_binding_names(pattern, out);
        }
        _ => {}
    }
}

/// The first name that a pattern of a `let` without `else` binds for the second
/// time. `seen` has the names bound so far.
fn first_repeated_binding<'p>(
    pattern: &'p Pattern,
    seen: &mut BTreeSet<&'p str>,
) -> Option<(&'p str, Span)> {
    let repeated = |name: &'p str, seen: &mut BTreeSet<&'p str>| {
        (!seen.insert(name)).then_some((name, pattern.span))
    };
    match &pattern.kind {
        PatternKind::Var(name) => repeated(name, seen),
        PatternKind::Variant { args, .. } => args
            .iter()
            .find_map(|arg| first_repeated_binding(arg, seen)),
        PatternKind::Struct { fields, .. } => fields
            .iter()
            .find_map(|field| first_repeated_binding(&field.pattern, seen)),
        PatternKind::Binding {
            name,
            pattern: inner,
        } => repeated(name, seen).or_else(|| first_repeated_binding(inner, seen)),
        _ => None,
    }
}

/// Gives the first `let` of a destructuring `let` the whole pattern, for the
/// checker: the others name only the parts that the pattern binds.
fn keep_let_pattern(stmts: &mut [Stmt], pattern: Pattern) {
    if let Some(Stmt::Let { pattern: whole, .. }) = stmts.first_mut() {
        *whole = Some(Box::new(pattern));
    }
}

/// `{ let whole: T = e; whole }`, the matched value of a `let P: T = e;`.
fn whole_value(expr: Expr, ty: Option<TypeExpr>) -> Expr {
    let name = LET_WHOLE_BINDING.to_string();
    let span = expr.span;
    let binding = Stmt::Let {
        name: name.clone(),
        mutable: false,
        ty,
        pattern: None,
        expr,
        span,
    };
    let block = Block {
        stmts: vec![binding],
        tail: Some(Box::new(Expr::var(name, span))),
        span,
    };
    Expr {
        kind: ExprKind::Block { block },
        span,
    }
}

/// The bounds of a type parameter or of an associated type.
#[derive(Default)]
struct ParsedBounds {
    names: Vec<String>,
    /// `Iterator`, `Item` and `Int` for `Iterator[Item = Int]`.
    items: Vec<(String, String, TypeExpr, Span)>,
}

impl ParsedBounds {
    /// What these bounds say about the associated types of `owner`.
    fn items_of(self, owner: TypeExpr) -> ItemBound<TypeExpr> {
        let equal = self.items.into_iter().map(|(bound, name, ty, span)| {
            let named = |name: String, arg| TypeExpr {
                kind: TypeKind::Named {
                    name,
                    args: vec![arg],
                },
                span,
            };
            let of_trait = named(bound.clone(), owner.clone());
            EqualType {
                item: named(format!("{ASSOCIATED_TYPE_PREFIX}{name}"), of_trait),
                bound,
                name,
                ty,
                span,
            }
        });
        ItemBound {
            equal: equal.collect(),
            span: owner.span,
            owner,
            bounds: Vec::new(),
        }
    }
}

fn named_type(name: &str, span: Span) -> TypeExpr {
    TypeExpr {
        kind: TypeKind::Named {
            name: name.to_string(),
            args: Vec::new(),
        },
        span,
    }
}

/// Source text of a type: `Int64`, `Option[UInt8]`.
fn type_repr_text(ty: &TypeExpr) -> String {
    if let Some((owner, name)) = associated_type(ty) {
        return format!("{}::{name}", type_repr_text(owner));
    }
    match &ty.kind {
        TypeKind::Named { name, args } if name == "Fn" => function_type_text(args, type_repr_text),
        TypeKind::Named { name, args } if args.is_empty() => name.clone(),
        TypeKind::Named { name, args } => format!(
            "{}[{}]",
            name,
            args.iter()
                .map(type_repr_text)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        TypeKind::Unit => "()".to_string(),
        TypeKind::DynTrait { trait_name } => format!("dyn {trait_name}"),
        TypeKind::Hole => "_".to_string(),
        TypeKind::WithEffects { result, .. } => type_repr_text(result),
    }
}

/// `(start, end, inclusive)` of a bounded range expression (`a..b`,
/// `a..=b`); any other expression is handed back.
/// Marks a parsed function `total` when a `total` modifier preceded it.
fn with_total(mut func: Function, total: Option<Span>) -> Function {
    func.is_total = total.is_some();
    func
}

/// The contract in the head of a function.
#[derive(Default)]
struct ContractClauses {
    requires: Option<Expr>,
    ensures: Option<Expr>,
    requires_count: u32,
    ensures_count: u32,
    /// The expression after `decreases`.
    measure: Option<Expr>,
}

/// Adds one written contract clause to the clauses parsed before it:
/// `requires a requires b` becomes `a && b`, and a third clause `c` becomes
/// `(a && b) && c`. `ir::contract_clauses` undoes this for printing.
fn conjoin_contract_clause(previous: Option<Expr>, clause: Expr) -> Expr {
    match previous {
        None => clause,
        Some(previous) => Expr {
            span: Span::new(previous.span.start, clause.span.end),
            kind: ExprKind::Binary {
                op: BinOp::And,
                lhs: Box::new(previous),
                rhs: Box::new(clause),
            },
        },
    }
}

fn split_range_call(expr: Expr) -> Result<(Expr, Expr, bool), Expr> {
    let range_kind = |callee: &Expr| match &callee.kind {
        ExprKind::Var(name) if name == RANGE_BUILTIN => Some(false),
        ExprKind::Var(name) if name == RANGE_INCLUSIVE_BUILTIN => Some(true),
        _ => None,
    };
    let span = expr.span;
    match expr.kind {
        ExprKind::Call {
            callee,
            args,
            arg_names,
            type_args,
            is_path,
        } => match (range_kind(&callee), <[Expr; 2]>::try_from(args)) {
            (Some(inclusive), Ok([lo, hi])) => Ok((lo, hi, inclusive)),
            (_, Ok(args)) => Err(Expr {
                kind: ExprKind::Call {
                    callee,
                    args: args.into(),
                    arg_names,
                    type_args,
                    is_path,
                },
                span,
            }),
            (_, Err(args)) => Err(Expr {
                kind: ExprKind::Call {
                    callee,
                    args,
                    arg_names,
                    type_args,
                    is_path,
                },
                span,
            }),
        },
        kind => Err(Expr { kind, span }),
    }
}

/// Puts `label` on the loop of a parsed loop form: `while` and `loop`
/// directly, and the loop inside the expression a `for` desugars to.
fn set_loop_label(expr: &mut Expr, label: String) -> bool {
    match &mut expr.kind {
        ExprKind::While { label: slot, .. } | ExprKind::Loop { label: slot, .. } => {
            *slot = Some(label);
            true
        }
        // A `for` loop desugars to `if true { let ..; loop { .. } }`.
        ExprKind::If {
            then_block: block, ..
        }
        | ExprKind::Block { block } => {
            for stmt in &mut block.stmts {
                if let Stmt::Expr { expr, .. } = stmt {
                    if matches!(expr.kind, ExprKind::While { .. } | ExprKind::Loop { .. }) {
                        return set_loop_label(expr, label);
                    }
                }
            }
            match block.tail.as_deref_mut() {
                Some(tail)
                    if matches!(tail.kind, ExprKind::While { .. } | ExprKind::Loop { .. }) =>
                {
                    set_loop_label(tail, label)
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// Expressions that end in a block: they can be statements without `;`,
/// and a match arm with such a body needs no trailing comma.
fn is_block_like(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::If { .. }
            | ExprKind::Match { .. }
            | ExprKind::While { .. }
            | ExprKind::Loop { .. }
            | ExprKind::Block { .. }
            | ExprKind::UnsafeBlock { .. }
    )
}

/// Splits the float token of a nested tuple index (`t.0.1` lexes `0.1` as
/// one float) into its two element indexes.
fn split_nested_tuple_index(literal: &crate::lexer::FloatLiteralToken) -> Option<(String, String)> {
    if literal.suffix.is_some() {
        return None;
    }
    let (first, second) = literal.raw_text.split_once('.')?;
    let is_index = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if !is_index(first) || !is_index(second) {
        return None;
    }
    let normalize = |part: &str| part.parse::<u64>().ok().map(|value| value.to_string());
    Some((normalize(first)?, normalize(second)?))
}

/// Read the header for package discovery. Use the ordinary recovery rules
/// on the header tokens when, for example, a semicolon is missing.
pub(crate) fn declarations(source: &str) -> Option<(Option<ModuleDecl>, Vec<ImportDecl>)> {
    let mut parser = Parser::new("", crate::lexer::declarations(source));
    parser.source = source;
    parser.declarations().or_else(|| {
        let (_, program) = foreign_forms::parse(source, "", parser.tokens, None, &mut Vec::new());
        program.map(|program| (program.module, program.imports))
    })
}

pub fn parse(source: &str, file: &str) -> (Option<Program>, Vec<Diagnostic>) {
    let _parse = crate::telemetry::work::phase("parse");
    crate::telemetry::work::count("files_parsed", 1);
    crate::telemetry::work::count("bytes_parsed", source.len() as u64);
    let (program, diagnostics, _stats) = parse_with_stats(source, file);
    (program, diagnostics)
}

/// Like [`parse`], with the names of types as the source has them: `UInt` stays, which is
/// `USize` in every other program. The formatter uses it.
pub fn parse_as_written(source: &str, file: &str) -> (Option<Program>, Vec<Diagnostic>) {
    #[cfg(test)]
    let _recorded = crate::port_corpus::text_in_library("parser::parse_as_written", file, source);
    let (tokens, mut diagnostics) = lex(source, file);
    let mut parser = Parser::new(file, tokens);
    parser.source = source;
    parser.keeps_names = true;
    let program = parser.parse_program();
    diagnostics.extend(parser.diagnostics);
    keep_first_error_of_names(&mut diagnostics);
    (program, diagnostics)
}

/// Like [`parse`], also with the range of each item in the source: from its first token,
/// which can be an attribute or `pub`, to its last one, such as the `;` of a constant.
/// `Item::span` leaves some of these out.
pub(crate) fn parse_with_item_ranges(
    source: &str,
    file: &str,
) -> (Option<Program>, Vec<Span>, Vec<Diagnostic>) {
    #[cfg(test)]
    let _recorded =
        crate::port_corpus::text_in_library("parser::parse_with_item_ranges", file, source);
    let (tokens, mut diagnostics) = lex(source, file);
    let mut parser = Parser::new(file, tokens);
    parser.source = source;
    let program = parser.parse_program();
    diagnostics.extend(parser.diagnostics);
    keep_first_error_of_names(&mut diagnostics);
    (program, parser.item_ranges, diagnostics)
}

/// Token-proportional parser step budget: every token may be inspected this many
/// times on average before the parser is considered stuck.
pub const PARSER_STEPS_PER_TOKEN: usize = 128;
/// Constant headroom added to the parser step budget for tiny inputs.
pub const PARSER_STEP_BUDGET_BASE: usize = 4096;

/// Work counters for one parse, used by termination regression tests and fuzzing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseStats {
    /// Number of tokens produced by the lexer, including the trailing EOF token.
    pub tokens: usize,
    /// Number of token inspections the parser performed.
    pub steps: usize,
    /// Maximum number of token inspections allowed for this input.
    pub budget: usize,
    /// True when the parser hit the budget and stopped early with `E1099`.
    pub budget_exhausted: bool,
}

pub fn parser_step_budget(token_count: usize) -> usize {
    token_count
        .saturating_mul(PARSER_STEPS_PER_TOKEN)
        .saturating_add(PARSER_STEP_BUDGET_BASE)
}

pub fn parse_with_stats(
    source: &str,
    file: &str,
) -> (Option<Program>, Vec<Diagnostic>, ParseStats) {
    parse_with_step_budget(source, file, None)
}

fn parse_with_step_budget(
    source: &str,
    file: &str,
    step_budget: Option<usize>,
) -> (Option<Program>, Vec<Diagnostic>, ParseStats) {
    #[cfg(test)]
    let _recorded = crate::port_corpus::text_in_library("parser::parse", file, source);
    let (tokens, mut diagnostics) = lex(source, file);
    let (mut parser, program) =
        foreign_forms::parse(source, file, tokens, step_budget, &mut diagnostics);
    let stats = parser.stats();
    if stats.budget_exhausted {
        parser.diagnostics.push(
            Diagnostic::error(
                "E1099",
                format!(
                    "parser stopped after {} steps without making progress ({} tokens)",
                    stats.steps, stats.tokens
                ),
                file,
                parser.tokens[parser.stuck_at.get().min(parser.tokens.len() - 1)].span,
            )
            .with_help(
                "this is a compiler bug; report the input and simplify the code near this location",
            ),
        );
    }
    diagnostics.extend(parser.diagnostics);
    keep_first_error_of_names(&mut diagnostics);
    (program, diagnostics, stats)
}

struct Parser<'a> {
    file: &'a str,
    tokens: Vec<Token>,
    index: usize,
    diagnostics: Vec<Diagnostic>,
    for_counter: usize,
    tuple_binding_counter: usize,
    /// Items synthesized while parsing another item (the payload structs of
    /// struct-like enum variants); emitted right after that item.
    pending_items: Vec<Item>,
    /// See [`parse_with_item_ranges`].
    item_ranges: Vec<Span>,
    /// What a `{` means in the expression being parsed.
    braces: BraceContext,
    source: &'a str,
    /// See [`parse_as_written`].
    keeps_names: bool,
    /// Where the statement starts that begins with a block expression
    /// (`if .. { .. }`), while its first expression is parsed. A `*` on the
    /// line after such a block reads a box and does not multiply, and
    /// `(*b).x = v` is no call of the block.
    block_statement: Option<usize>,
    /// Where the body of a match arm starts, while its first operand is parsed.
    arm_body: Option<usize>,
    /// The token right after the `}` of such a body, when the next arm starts there: it is no
    /// operator and no call.
    next_arm: Option<usize>,
    // Termination guard: every token inspection counts as one step. Once the
    // token-proportional budget is spent the parser only sees EOF, so every
    // parsing loop unwinds and `E1099` is reported instead of hanging.
    steps: Cell<usize>,
    step_budget: usize,
    stuck_at: Cell<usize>,
    levels: Levels,
    /// Byte offsets of `>` characters still to be consumed from a `>>` or
    /// `>>>` token that closed nested `<..>` type arguments (E1323).
    pending_angle_closes: Vec<usize>,
    /// The next type is the result of a function, so an `effects` clause after it
    /// belongs to that function.
    at_return_type: bool,
    /// In an `ensures` clause, where `old(e)` has a meaning of its own.
    in_ensures: bool,
    /// The file is a module of `std`.
    is_std: bool,
}

/// What a `{` means where an expression is parsed. Brackets and blocks inside
/// the expression switch back to `Operand`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BraceContext {
    /// `{ .. }` is a block expression, `name {}` and `name { field: .. }` are
    /// struct literals.
    Operand,
    /// A struct invariant: struct literals, but no block expressions. No
    /// block follows, so `name {}` is a literal.
    Invariant,
    /// An `if` or `while` condition, a `match` scrutinee or a contract: `{`
    /// starts the block that follows, also in `ready {}`. Only
    /// `name { field: .. }`, which cannot be a block, is a struct literal.
    BeforeBlock,
    /// A `for`, `if let` or `while let` head: `{` always starts the block
    /// that follows.
    BeforeBlockOnly,
}

enum ReturnInBlock {
    Stmt(Stmt),
    Tail(Expr),
}

#[derive(Debug, Clone)]
enum TupleLetPattern {
    Binding {
        name: String,
        span: Span,
    },
    Wildcard,
    Tuple {
        items: Vec<TupleLetPattern>,
    },
    /// `Point { x, y: py, .. }`: each field is projected by name.
    Struct {
        name: String,
        fields: Vec<(String, TupleLetPattern)>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttributeTarget {
    Function,
    AsyncFunction,
    ExternFunction,
    IntrinsicFunction,
    Method,
    TraitMethod,
    Struct,
    Field,
    /// A field of a tuple struct or a newtype.
    FieldWithoutName,
    Enum,
    Variant,
    Trait,
    Impl,
    Param,
    TypeAlias,
    RefinementType,
    Const,
    Effect,
}

impl AttributeTarget {
    fn has_body(self) -> bool {
        matches!(self, Self::Function | Self::AsyncFunction | Self::Method)
    }
}

/// Reported for an attribute that would do nothing without a message.
pub(crate) const ATTRIBUTE_WITHOUT_EFFECT: &str = "E1376";

/// The attributes that `liyana test` reads.
pub(crate) const TEST_ATTRIBUTES: &[&str] = &["test", "should_panic", "property", ALLOCATION_LIMIT];

/// The names of all attributes that something reads. `#[unstable]` is not here: only `std`
/// can have it.
pub(crate) fn known_attributes() -> impl Iterator<Item = &'static str> {
    TEST_ATTRIBUTES
        .iter()
        .copied()
        .chain([NO_SHARE, MUST_END, DERIVE, NAME])
        .chain(CONTRACTS.iter().map(|contract| contract.attribute))
        .chain([MAY_PANIC])
}

impl<'a> Parser<'a> {
    fn new(file: &'a str, tokens: Vec<Token>) -> Self {
        let step_budget = parser_step_budget(tokens.len());
        Parser {
            file,
            tokens,
            index: 0,
            diagnostics: Vec::new(),
            for_counter: 0,
            tuple_binding_counter: 0,
            pending_items: Vec::new(),
            item_ranges: Vec::new(),
            braces: BraceContext::Operand,
            source: "",
            keeps_names: false,
            block_statement: None,
            arm_body: None,
            next_arm: None,
            steps: Cell::new(0),
            step_budget,
            stuck_at: Cell::new(0),
            levels: Levels::default(),
            pending_angle_closes: Vec::new(),
            at_return_type: false,
            in_ensures: false,
            is_std: false,
        }
    }

    fn stats(&self) -> ParseStats {
        ParseStats {
            tokens: self.tokens.len(),
            steps: self.steps.get(),
            budget: self.step_budget,
            budget_exhausted: self.budget_exhausted() && self.levels.too_deep.is_none(),
        }
    }

    /// The parser reads nothing more: each token is the end of the file.
    fn budget_exhausted(&self) -> bool {
        self.steps.get() > self.step_budget || self.levels.too_deep.is_some()
    }

    fn parse_program(&mut self) -> Option<Program> {
        let program = self.parse_items();
        match self.levels.too_deep {
            None => program,
            Some(too_deep) => {
                // What follows this error comes from the text that the parser did not read.
                self.diagnostics.truncate(too_deep.diagnostics);
                self.diagnostics.push(too_deep.error(self.file));
                None
            }
        }
    }

    fn declarations(&mut self) -> Option<(Option<ModuleDecl>, Vec<ImportDecl>)> {
        let module = if self.at_kind(|k| matches!(k, TokenKind::KwModule)) {
            self.bump();
            let (path, span) = self.parse_path()?;
            self.expect(
                |k| matches!(k, TokenKind::Semi),
                "E1001",
                "expected ';' after module declaration",
            )?;
            self.is_std = path.first().is_some_and(|root| root == "std");
            Some(ModuleDecl { path, span })
        } else {
            None
        };

        let mut imports = Vec::new();
        while self.at_kind(|k| matches!(k, TokenKind::KwImport)) {
            let start = self.current_span().start;
            self.bump();
            let (path, path_span) = self.parse_path()?;
            self.expect(
                |k| matches!(k, TokenKind::Semi),
                "E1002",
                "expected ';' after import declaration",
            )?;
            imports.push(ImportDecl {
                path,
                span: Span::new(start, path_span.end),
            });
        }

        Some((module, imports))
    }

    fn parse_items(&mut self) -> Option<Program> {
        let start = self.current_span().start;
        let (module, imports) = self.declarations()?;
        let mut items = Vec::new();
        while !self.at_kind(|k| matches!(k, TokenKind::Eof)) {
            let item_start = self.index;
            match self.parse_item() {
                Some(item) => {
                    items.push(item);
                    items.append(&mut self.pending_items);
                    let last = &self.tokens[self.index.saturating_sub(1)];
                    let range = Span::new(self.tokens[item_start].span.start, last.span.end);
                    self.item_ranges.resize(items.len(), range);
                }
                None => {
                    if self.at_kind(|k| matches!(k, TokenKind::Eof)) {
                        break;
                    }
                    // Recovery must make progress: a failed item that consumed
                    // nothing would otherwise be retried forever.
                    if self.index == item_start {
                        self.bump();
                    }
                    self.recover_item();
                }
            }
        }

        crate::impl_heads::decide_in_file(&mut items);
        self.validate_unstable_members(&items);
        let end = self.current_span().end;
        Some(Program {
            module,
            imports,
            items,
            span: Span::new(start, end),
        })
    }

    fn parse_item(&mut self) -> Option<Item> {
        let attrs = self.parse_attributes();
        let visibility = self.parse_visibility_modifier();
        let total = self.parse_total_modifier("function");
        if self.at_kind(|k| matches!(k, TokenKind::KwExtern)) {
            self.validate_attributes(&attrs, AttributeTarget::ExternFunction);
            self.parse_extern_function(attrs, visibility)
                .map(Item::Function)
        } else if self.at_kind(|k| matches!(k, TokenKind::KwIntrinsic)) {
            self.validate_attributes(&attrs, AttributeTarget::IntrinsicFunction);
            self.parse_intrinsic_function(attrs, visibility)
                .map(Item::Function)
        } else if self.at_kind(|k| matches!(k, TokenKind::KwType)) {
            if visibility != Visibility::Private {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1091",
                        "visibility modifiers are not supported on `type` declarations",
                        self.file,
                        self.current_span(),
                    )
                    .with_help("remove the visibility modifier from this `type`"),
                );
            }
            self.parse_type_item(attrs)
        } else if self.at_kind(|k| matches!(k, TokenKind::KwConst)) {
            self.validate_attributes(&attrs, AttributeTarget::Const);
            if visibility != Visibility::Private {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1091",
                        "visibility modifiers are not supported on `const` items",
                        self.file,
                        self.current_span(),
                    )
                    .with_help("remove the visibility modifier from this `const` item"),
                );
            }
            self.parse_const_item(attrs).map(Item::Function)
        } else if self.at_kind(|k| matches!(k, TokenKind::KwUnsafe)) {
            let start = total
                .map(|span| span.start)
                .unwrap_or(self.current_span().start);
            self.bump();
            if !self.at_kind(|k| matches!(k, TokenKind::KwFn)) {
                self.diagnostics.push(Diagnostic::error(
                    "E1068",
                    "expected `fn` after `unsafe` item modifier",
                    self.file,
                    self.current_span(),
                ));
                return None;
            }
            self.validate_attributes(&attrs, AttributeTarget::Function);
            self.parse_function(attrs, false, true, start, false, visibility)
                .map(|func| Item::Function(with_total(func, total)))
        } else if self.at_kind(|k| matches!(k, TokenKind::KwAsync)) {
            let start = self.current_span().start;
            self.bump();
            if !self.at_kind(|k| matches!(k, TokenKind::KwFn)) {
                self.diagnostics.push(Diagnostic::error(
                    "E1052",
                    "expected `fn` after `async`",
                    self.file,
                    self.current_span(),
                ));
                return None;
            }
            self.validate_attributes(&attrs, AttributeTarget::AsyncFunction);
            self.parse_function(attrs, true, false, start, false, visibility)
                .map(Item::Function)
        } else if self.at_kind(|k| matches!(k, TokenKind::KwFn)) {
            let start = total
                .map(|span| span.start)
                .unwrap_or(self.current_span().start);
            self.validate_attributes(&attrs, AttributeTarget::Function);
            self.parse_function(attrs, false, false, start, false, visibility)
                .map(|func| Item::Function(with_total(func, total)))
        } else if self.at_kind(|k| matches!(k, TokenKind::KwStruct)) {
            self.validate_attributes(&attrs, AttributeTarget::Struct);
            self.parse_struct(attrs, visibility).map(Item::Struct)
        } else if self.at_kind(|k| matches!(k, TokenKind::KwEnum)) {
            self.validate_attributes(&attrs, AttributeTarget::Enum);
            self.parse_enum(attrs, visibility).map(Item::Enum)
        } else if self.at_kind(|k| matches!(k, TokenKind::KwTrait)) {
            self.validate_attributes(&attrs, AttributeTarget::Trait);
            self.parse_trait(attrs, visibility).map(Item::Trait)
        } else if self.at_kind(|k| matches!(k, TokenKind::KwImpl)) {
            self.validate_attributes(&attrs, AttributeTarget::Impl);
            self.parse_impl(attrs, visibility).map(Item::Impl)
        } else if self.at_effect_declaration() {
            self.validate_attributes(&attrs, AttributeTarget::Effect);
            self.parse_effect_declaration(visibility).map(Item::Effect)
        } else if self.at_newtype_declaration() {
            self.validate_attributes(&attrs, AttributeTarget::Struct);
            self.parse_newtype(attrs, visibility).map(Item::Struct)
        } else if self.at_function_spec() {
            self.report_function_spec();
            None
        } else {
            let span = self.current_span();
            self.diagnostics.push(
                Diagnostic::error(
                    "E1003",
                    "expected item declaration (`fn`, `async fn`, `unsafe fn`, `extern \"C\" fn`, `intrinsic fn`, `type`, `const`, `struct`, `enum`, `trait`, `impl`, `newtype`, `effect`)",
                    self.file,
                    span,
                )
                .with_help("define functions or types at module scope"),
            );
            None
        }
    }

    /// Parses the visibility of a tuple struct field. `pub (` starts either
    /// `pub(crate)` or a parenthesized field type (`pub (Int, Int)`).
    fn parse_tuple_field_visibility(&mut self) -> Visibility {
        if self.at_kind(|k| matches!(k, TokenKind::KwPub)) && self.pub_before_paren_type() {
            self.bump();
            return Visibility::Public;
        }
        self.parse_visibility_modifier()
    }

    /// At `pub` of a tuple struct field: whether a `(` follows that opens the
    /// field's type. It does not in `pub(crate) T` and in a misspelt
    /// restriction like `pub(crat) T`, where the type comes after the `)`.
    fn pub_before_paren_type(&self) -> bool {
        let kind = |offset: usize| self.peek(offset).map(|token| &token.kind);
        if !matches!(kind(1), Some(TokenKind::LParen)) {
            return false;
        }
        if matches!(kind(2), Some(TokenKind::KwCrate)) {
            return false;
        }
        // The parentheses of a restriction hold words, not a list or
        // brackets. A type that never closes is reported by `parse_type`.
        let mut after = 2;
        while !matches!(kind(after), Some(TokenKind::RParen)) {
            if matches!(
                kind(after),
                None | Some(
                    TokenKind::Comma
                        | TokenKind::LParen
                        | TokenKind::LBracket
                        | TokenKind::Semi
                        | TokenKind::Eof
                )
            ) {
                return true;
            }
            after += 1;
        }
        let empty = after == 2;
        let type_follows = matches!(
            kind(after + 1),
            Some(
                TokenKind::Ident(_) | TokenKind::LParen | TokenKind::KwDyn | TokenKind::Underscore
            )
        );
        empty || !type_follows
    }

    fn parse_visibility_modifier(&mut self) -> Visibility {
        if self.at_kind(|k| matches!(k, TokenKind::KwPriv)) {
            self.bump();
            return Visibility::Private;
        }
        if !self.at_kind(|k| matches!(k, TokenKind::KwPub)) {
            return Visibility::Private;
        }

        self.bump();
        if !self.at_kind(|k| matches!(k, TokenKind::LParen)) {
            return Visibility::Public;
        }

        let marker_span = self.current_span();
        self.bump(); // (
        if !self.at_kind(|k| matches!(k, TokenKind::KwCrate)) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1090",
                    "expected `crate` in visibility modifier `pub(crate)`",
                    self.file,
                    marker_span,
                )
                .with_help("use `pub` or `pub(crate)`"),
            );
            while !self.at_kind(|k| matches!(k, TokenKind::RParen | TokenKind::Eof)) {
                self.bump();
            }
            let _ = self.expect(
                |k| matches!(k, TokenKind::RParen),
                "E1090",
                "expected ')' after visibility modifier",
            );
            return Visibility::Public;
        }

        self.bump(); // crate
        let _ = self.expect(
            |k| matches!(k, TokenKind::RParen),
            "E1090",
            "expected ')' after visibility modifier",
        );
        Visibility::Crate
    }

    /// `#[no_share]` is a promise about a body, so nothing else can have it.
    fn validate_no_share(&mut self, attrs: &[Attribute], target: AttributeTarget) {
        for attr in attrs.iter().filter(|attr| attr.name == NO_SHARE) {
            let (message, help) = if !target.has_body() {
                (
                    format!(
                        "`#[no_share]` is not supported on {}",
                        self.attribute_target_label(target)
                    ),
                    "write `#[no_share]` before a function or method with a body",
                )
            } else if !attr.args.is_empty() {
                (
                    "`#[no_share]` takes no arguments".to_string(),
                    "write `#[no_share]`",
                )
            } else {
                continue;
            };
            self.diagnostics
                .push(Diagnostic::error("E1373", message, self.file, attr.span).with_help(help));
        }
    }

    /// An attribute such as `#[no_alloc]` is a promise about the code of a function and of
    /// all that it calls.
    fn validate_cost_contracts(&mut self, attrs: &[Attribute], target: AttributeTarget) {
        let names = CONTRACTS.iter().map(|contract| contract.attribute);
        for name in names {
            let mut found = attrs.iter().filter(|attr| attr.name == name);
            let Some(first) = found.next() else {
                continue;
            };
            if !target.has_body() {
                let help = match target {
                    AttributeTarget::ExternFunction | AttributeTarget::IntrinsicFunction => {
                        "the compiler does not see the code of this function, so it cannot check \
                         the promise"
                            .to_string()
                    }
                    AttributeTarget::TraitMethod => {
                        format!("write `#[{name}]` before the method in each `impl`")
                    }
                    _ => format!("write `#[{name}]` before a function or method with a body"),
                };
                let target = self.attribute_target_label(target);
                let message = format!("`#[{name}]` is not supported on {target}");
                self.diagnostics.push(
                    Diagnostic::error(MISPLACED, message, self.file, first.span).with_help(help),
                );
                continue;
            }
            let fix = |attr: &Attribute, message: String, text: String| SuggestedFix {
                message,
                replacement: Some(text),
                start: Some(attr.span.start),
                end: Some(attr.span.end),
                confidence: Confidence::certain_if(true),
            };
            if !first.args.is_empty() {
                let text = format!("#[{name}]");
                let message = format!("`{text}` takes no arguments");
                self.diagnostics.push(
                    Diagnostic::error(MISPLACED, message, self.file, first.span).with_fix(fix(
                        first,
                        format!("write `{text}`"),
                        text,
                    )),
                );
            }
            for again in found {
                let message = format!("`#[{name}]` is there twice");
                self.diagnostics.push(
                    Diagnostic::error(MISPLACED, message, self.file, again.span).with_fix(fix(
                        again,
                        "remove this one".to_string(),
                        String::new(),
                    )),
                );
            }
        }
    }

    /// `#[may_panic(overflow, reason = "..")]` accepts the places of one kind in the body of
    /// a function (see [`crate::panic_setting`]).
    fn validate_may_panic(&mut self, attrs: &[Attribute], target: AttributeTarget) {
        let mut seen = BTreeSet::new();
        for attr in attrs.iter().filter(|attr| attr.name == MAY_PANIC) {
            let first = attr.args.iter().find_map(|arg| match arg {
                AttributeArg::Positional(value) => Some(&value.kind),
                AttributeArg::Named { .. } => None,
            });
            let kind = match first {
                Some(AttributeValueKind::Ident(kind)) => Some(kind.as_str()),
                _ => None,
            };
            let is_kind = kind.is_some_and(|kind| panic_setting::kinds().any(|it| it == kind));
            let form = format!(
                "write `#[{MAY_PANIC}({}, reason = \"..\")]`",
                kind.filter(|_| is_kind).unwrap_or("overflow")
            );
            let (message, help) = if !target.has_body() {
                (
                    format!(
                        "`#[{MAY_PANIC}(..)]` is not supported on {}",
                        self.attribute_target_label(target)
                    ),
                    format!("write `#[{MAY_PANIC}(..)]` before a function or method with a body"),
                )
            } else if kind == Some("panic") {
                (
                    format!("`#[{MAY_PANIC}(..)]` is not for `panic`"),
                    "remove the attribute: a call of `panic` is allowed without it, because the \
                     code shows it"
                        .to_string(),
                )
            } else if !is_kind {
                let kinds = panic_setting::kinds().map(|kind| format!("`{kind}`"));
                let kinds = kinds.collect::<Vec<_>>().join(", ");
                (
                    match kind {
                        Some(kind) => format!("`#[{MAY_PANIC}(..)]` has no kind `{kind}`"),
                        None => format!("`#[{MAY_PANIC}(..)]` needs the kind of the places"),
                    },
                    format!("the kinds are {kinds}; {form}"),
                )
            } else if panic_setting::accepted_by(attr).is_none() {
                (
                    format!("`#[{MAY_PANIC}(..)]` needs one kind and a reason"),
                    format!("{form}, with a text that says why this cannot happen or is right"),
                )
            } else if !seen.insert(kind) {
                (
                    format!(
                        "`#[{MAY_PANIC}(..)]` is there twice for `{}`",
                        kind.unwrap_or_default()
                    ),
                    "write one attribute with one reason for each kind".to_string(),
                )
            } else {
                continue;
            };
            self.diagnostics.push(
                Diagnostic::error(WRONG_MAY_PANIC, message, self.file, attr.span).with_help(help),
            );
        }
    }

    fn report_attribute_without_effect(
        &mut self,
        attr: &Attribute,
        message: String,
        help: impl Into<String>,
    ) {
        self.diagnostics.push(
            Diagnostic::error(ATTRIBUTE_WITHOUT_EFFECT, message, self.file, attr.span)
                .with_help(help),
        );
    }

    fn report_unknown_attribute(&mut self, attr: &Attribute) {
        let name = &attr.name;
        if is_wrong_name(name) {
            return;
        }
        let near = suggest::closest_name(name, known_attributes());
        let help = if let Some(near) = &near {
            format!("did you mean `#[{near}]`?")
        } else {
            let names: Vec<_> = known_attributes().map(|name| format!("`{name}`")).collect();
            format!("the known attributes are {}", names.join(", "))
        };
        self.report_attribute_without_effect(attr, format!("unknown attribute `#[{name}]`"), help);
        if let (Some(near), true, Some(diagnostic)) =
            (near, attr.args.is_empty(), self.diagnostics.last_mut())
        {
            diagnostic.suggested_fixes.push(SuggestedFix {
                message: format!("replace the attribute with `#[{near}]`"),
                replacement: Some(format!("#[{near}]")),
                start: Some(attr.span.start),
                end: Some(attr.span.end),
                confidence: Confidence::Guess,
            });
        }
    }

    /// `liyana test` runs functions of a file, so the attributes of a test do
    /// nothing anywhere else.
    fn validate_test_attributes(&mut self, attrs: &[Attribute], target: AttributeTarget) {
        let has = |name: &str| attrs.iter().any(|attr| attr.name == name);
        for attr in attrs {
            let name = attr.name.as_str();
            // `validate_allocation_limit` has the errors of the limit.
            if !TEST_ATTRIBUTES.contains(&name) || name == ALLOCATION_LIMIT {
                continue;
            }
            if target != AttributeTarget::Function {
                self.report_attribute_without_effect(
                    attr,
                    format!(
                        "`#[{name}]` is not supported on {}",
                        self.attribute_target_label(target)
                    ),
                    format!("write `#[{name}]` before a function that is not `async` and not in an `impl` block"),
                );
            } else if name == "property" {
                let is_valid = match attr.args.as_slice() {
                    [] => true,
                    [AttributeArg::Named { name, value, .. }] => {
                        name == "iterations"
                            && matches!(value.kind, AttributeValueKind::Int(count) if count > 0)
                    }
                    _ => false,
                };
                if !is_valid {
                    self.report_attribute_without_effect(
                        attr,
                        "invalid arguments of `#[property]`".to_string(),
                        "write `#[property]` or `#[property(iterations = 32)]`, with a number above 0",
                    );
                }
            } else if !attr.args.is_empty() {
                self.report_attribute_without_effect(
                    attr,
                    format!("`#[{name}]` takes no arguments"),
                    format!("write `#[{name}]`"),
                );
            } else if name == "should_panic" && !has("test") {
                self.report_attribute_without_effect(
                    attr,
                    "`#[should_panic]` on a function that is no test".to_string(),
                    "write `#[test]` before the function too",
                );
            }
        }
    }

    /// `#[allocation_limit(N)]` belongs to a `#[test]`, because only a run shows how much
    /// memory a function requests.
    fn validate_allocation_limit(&mut self, attrs: &[Attribute], target: AttributeTarget) {
        let mut found = attrs.iter().filter(|attr| attr.name == ALLOCATION_LIMIT);
        let Some(first) = found.next() else {
            return;
        };
        let has = |name: &str| attrs.iter().any(|attr| attr.name == name);
        let label = self.attribute_target_label(target);
        let has_bad_argument = self.diagnostics.iter().any(|error| {
            let mut spans = error.spans.iter();
            spans.any(|it| first.span.start < it.start && it.end <= first.span.end)
        });
        let mut report = |attr: &Attribute, message: String, help: &str| {
            let error = Diagnostic::error(WRONG_LIMIT, message, self.file, attr.span);
            self.diagnostics.push(error.with_help(help));
        };
        let no_alloc = "a limit is for a `#[test]` only; `#[no_alloc]` before a function or \
                        method with a body promises that it never requests memory";
        if target != AttributeTarget::Function {
            let message = format!("`#[{ALLOCATION_LIMIT}(..)]` is not supported on {label}");
            report(first, message, no_alloc);
            return;
        }
        if has("property") {
            let message = format!("`#[{ALLOCATION_LIMIT}(..)]` on a `#[property]`");
            let help = "write a `#[test]` with the largest value: each case of a property has \
                        other values, so one number does not fit all of them";
            report(first, message, help);
            return;
        }
        if !has("test") {
            let message = format!("`#[{ALLOCATION_LIMIT}(..)]` on a function that is no test");
            report(first, message, no_alloc);
            return;
        }
        let argument = match first.args.as_slice() {
            [AttributeArg::Positional(value)] => Some(&value.kind),
            _ => None,
        };
        let help = "write the most bytes that the test may request: `#[allocation_limit(1_000)]`";
        match argument {
            Some(AttributeValueKind::Int(0..)) => {}
            Some(AttributeValueKind::Int(number)) => {
                let message = format!("the limit of a test cannot be below 0: `{number}`");
                report(first, message, help);
            }
            Some(AttributeValueKind::Ident(name)) => {
                let message = format!("the limit of a test is a number, not a name: `{name}`");
                report(first, message, help);
            }
            // A number that is too large has an error of its own.
            _ if has_bad_argument => {}
            _ => {
                let message = format!("`#[{ALLOCATION_LIMIT}(..)]` takes one number of bytes");
                report(first, message, help);
            }
        }
        for again in found {
            let message = format!("`#[{ALLOCATION_LIMIT}(..)]` is there twice");
            report(again, message, "remove one of them: a test has one limit");
        }
    }

    /// `liyana test` calls a `#[test]` function without arguments.
    fn validate_test_parameters(
        &mut self,
        attrs: &[Attribute],
        params: &[Param],
        generics: &[GenericParam],
    ) {
        let (what, help) = match (params, generics) {
            ([], []) => return,
            ([], _) => (
                "type parameters",
                "write the type for each of them: `liyana test` cannot choose one",
            ),
            _ => (
                "parameters",
                "write `#[property]` for a function that `liyana test` calls with many values",
            ),
        };
        for attr in attrs.iter().filter(|attr| attr.name == "test") {
            let message = format!("`#[test]` on a function with {what}");
            self.report_attribute_without_effect(attr, message, help);
        }
    }

    /// Reports `E1358` for a `#[derive(..)]` that is not a list of known traits before
    /// a struct or an enum.
    fn validate_derives(&mut self, attrs: &[Attribute], target: AttributeTarget) {
        let known = || {
            let names: Vec<_> = derive::known_names()
                .map(|name| format!("`{name}`"))
                .collect();
            names.join(", ")
        };
        let mut seen = BTreeSet::new();
        for attr in attrs.iter().filter(|attr| attr.name == DERIVE) {
            if !matches!(target, AttributeTarget::Struct | AttributeTarget::Enum) {
                let label = self.attribute_target_label(target);
                let help = match target {
                    AttributeTarget::RefinementType => {
                        "remove it: the type has the traits of its base already; a `newtype` \
                         has only the ones that it derives"
                    }
                    _ => "write `#[derive(..)]` before a struct or an enum",
                };
                self.report_derive(
                    attr.span,
                    format!("`#[derive(..)]` is not supported on {label}"),
                    help.to_string(),
                );
                continue;
            }
            if attr.args.is_empty() {
                self.report_derive(
                    attr.span,
                    "`#[derive(..)]` names no trait".to_string(),
                    format!("write `#[derive(Eq, Debug)]`; the traits are {}", known()),
                );
            }
            for arg in &attr.args {
                let (name, span) = match arg {
                    AttributeArg::Positional(value) => match &value.kind {
                        AttributeValueKind::Ident(name) => (Some(name.as_str()), value.span),
                        _ => (None, value.span),
                    },
                    AttributeArg::Named { span, .. } => (None, *span),
                };
                let Some(name) = name else {
                    self.report_derive(
                        span,
                        "`#[derive(..)]` takes names of traits".to_string(),
                        format!("write `#[derive(Eq, Debug)]`; the traits are {}", known()),
                    );
                    continue;
                };
                if !derive::known_names().any(|known| known == name) {
                    self.report_unknown_derive(name, span, known());
                } else if !seen.insert(name) {
                    self.report_derive(
                        span,
                        format!("`{name}` is derived twice"),
                        format!("remove one `{name}`"),
                    );
                }
            }
        }
    }

    /// `#[unstable]` belongs to a declaration of `std` that a program can name.
    fn validate_unstable(&mut self, attrs: &[Attribute], target: AttributeTarget) {
        let marks = attrs.iter().filter(|attr| attr.name == UNSTABLE);
        for (index, attr) in marks.enumerate() {
            let (message, help) = match target {
                _ if !self.is_std => (
                    "`#[unstable]` is only for `std`".to_string(),
                    "remove it: a package says with its version what can change",
                ),
                AttributeTarget::Field
                | AttributeTarget::Variant
                | AttributeTarget::Param
                | AttributeTarget::Impl
                | AttributeTarget::Effect => (
                    format!(
                        "`#[unstable]` is not supported on {}",
                        self.attribute_target_label(target)
                    ),
                    "write `#[unstable]` before the function, the type, the trait or the constant",
                ),
                _ if index > 0 => (
                    "`#[unstable]` is there twice".to_string(),
                    "remove this one",
                ),
                _ if !attr.args.is_empty() => (
                    "`#[unstable]` takes no arguments".to_string(),
                    "write `#[unstable]`",
                ),
                _ => continue,
            };
            self.report_attribute_without_effect(attr, message, help);
        }
    }

    /// A program uses the method that the trait declares, so a mark in the `impl` of a trait
    /// would do nothing. An associated type changes together with its trait.
    fn validate_unstable_members(&mut self, items: &[Item]) {
        if !self.is_std {
            return;
        }
        for item in items {
            let (methods, types) = match item {
                Item::Impl(block) if !block.is_inherent => (&block.methods[..], &block.types[..]),
                Item::Impl(block) => (&[][..], &block.types[..]),
                Item::Trait(it) => (&[][..], &it.types[..]),
                _ => continue,
            };
            let methods = methods.iter().flat_map(|method| &method.attrs);
            let methods = methods.map(|attr| (attr, "a method in the `impl` of a trait"));
            let types = types.iter().flat_map(|ty| &ty.attrs);
            let types = types.map(|attr| (attr, "an associated type"));
            for (attr, place) in methods.chain(types) {
                if attr.name == UNSTABLE {
                    self.report_attribute_without_effect(
                        attr,
                        format!("`#[unstable]` is not supported on {place}"),
                        "write `#[unstable]` before the trait or its method",
                    );
                }
            }
        }
    }

    /// `#[name("..")]` is one text before a field that has a name.
    fn validate_field_name(&mut self, attrs: &[Attribute], target: AttributeTarget) {
        let found = attrs.iter().filter(|attr| attr.name == NAME);
        for (index, attr) in found.enumerate() {
            if target != AttributeTarget::Field {
                self.report_attribute_without_effect(
                    attr,
                    format!(
                        "`#[name(..)]` is not supported on {}",
                        self.attribute_target_label(target)
                    ),
                    "write `#[name(\"userId\")]` before a field with a name, in a struct or in a \
                     variant with `{ .. }`",
                );
                continue;
            }
            let (message, help) = if index > 0 {
                (
                    "`#[name(..)]` is there twice",
                    "remove one of the two: a field has one name in written data",
                )
            } else if field_names::renamed(attr).is_none() {
                (
                    "`#[name(..)]` takes one text that is not empty",
                    "write `#[name(\"userId\")]` with the name that the field has in written data",
                )
            } else {
                continue;
            };
            self.diagnostics
                .push(Diagnostic::error("E1396", message, self.file, attr.span).with_help(help));
        }
    }

    /// Reports `E1395` for two fields that have one name in written data. Two fields that
    /// have one name in the source are an error of their own.
    fn check_written_names(&mut self, fields: &[Field]) {
        for (index, field) in fields.iter().enumerate() {
            let name = field_names::written(&field.name, &field.attrs);
            let mut before = fields[..index].iter();
            let same = before.find(|it| field_names::written(&it.name, &it.attrs) == name);
            let Some(other) = same.filter(|it| it.name != field.name) else {
                continue;
            };
            let message = format!(
                "the fields '{}' and '{}' both have the name \"{}\" in written data",
                other.name,
                field.name,
                name.escape_debug()
            );
            // The place of the attribute, on the field that has one.
            let attr = [field, other].iter().find_map(|it| {
                let mut attrs = it.attrs.iter();
                attrs.find(|attr| attr.name == NAME).map(|attr| attr.span)
            });
            self.diagnostics.push(
                Diagnostic::error("E1395", message, self.file, attr.unwrap_or(field.span))
                    .with_help("give one of the two fields another name with `#[name(\"..\")]`"),
            );
        }
    }

    /// Reports `E2027` for a `#[must_end(..)]` that is not a list of names before a
    /// struct or an enum. The type checker looks for the methods.
    fn validate_must_end(&mut self, attrs: &[Attribute], target: AttributeTarget) {
        let mut seen = BTreeSet::new();
        let marked = attrs.iter().filter(|attr| attr.name == MUST_END);
        for (index, attr) in marked.enumerate() {
            let example = "write `#[must_end(commit, rollback)]` with the methods that end a value";
            if !matches!(target, AttributeTarget::Struct | AttributeTarget::Enum) {
                let label = self.attribute_target_label(target);
                self.report_must_end(
                    attr.span,
                    format!("`#[must_end(..)]` is not supported on {label}"),
                    "write `#[must_end(..)]` before a struct or an enum",
                );
                continue;
            }
            if index > 0 {
                self.report_must_end(
                    attr.span,
                    "`#[must_end(..)]` is there twice".to_string(),
                    "write one list with all methods",
                );
                continue;
            }
            if attr.args.is_empty() {
                let message = "`#[must_end(..)]` names no method".to_string();
                self.report_must_end(attr.span, message, example);
            }
            for arg in &attr.args {
                let (name, span) = match arg {
                    AttributeArg::Positional(value) => match &value.kind {
                        AttributeValueKind::Ident(name) => (Some(name.as_str()), value.span),
                        _ => (None, value.span),
                    },
                    AttributeArg::Named { span, .. } => (None, *span),
                };
                let Some(name) = name else {
                    let message = "`#[must_end(..)]` takes names of methods".to_string();
                    self.report_must_end(span, message, example);
                    continue;
                };
                if !seen.insert(name) {
                    let message = format!("`{name}` is in the list twice");
                    self.report_must_end(span, message, "remove one of the two");
                }
            }
        }
    }

    fn report_must_end(&mut self, span: Span, message: String, help: &str) {
        self.diagnostics
            .push(Diagnostic::error("E2027", message, self.file, span).with_help(help));
    }

    fn report_derive(&mut self, span: Span, message: String, help: String) {
        self.diagnostics
            .push(Diagnostic::error("E1358", message, self.file, span).with_help(help));
    }

    fn report_unknown_derive(&mut self, name: &str, span: Span, known: String) {
        if is_wrong_name(name) {
            return;
        }
        let near = match name {
            // The names of these traits in Rust.
            "PartialEq" => Some("Eq".to_string()),
            "PartialOrd" => Some("Ord".to_string()),
            _ => suggest::closest_name(name, derive::known_names()),
        };
        let help = match &near {
            Some(near) => format!("did you mean `{near}`?"),
            None => {
                format!("the traits are {known}; write an `impl` block for a trait of the program")
            }
        };
        self.report_derive(span, format!("cannot derive `{name}`"), help);
        if let (Some(near), Some(diagnostic)) = (near, self.diagnostics.last_mut()) {
            let is_same = matches!(name, "PartialEq" | "PartialOrd");
            diagnostic.suggested_fixes.push(SuggestedFix {
                message: format!("replace '{name}' with `{near}`"),
                replacement: Some(near),
                start: Some(span.start),
                end: Some(span.end),
                confidence: Confidence::certain_if(is_same),
            });
        }
    }

    /// What the attributes before a member of a trait or an `impl` block belong to: a
    /// constant, a type, or a `method`.
    fn member_target(&self, method: AttributeTarget) -> AttributeTarget {
        if self.at_kind(|k| matches!(k, TokenKind::KwConst)) {
            AttributeTarget::Const
        } else if self.at_kind(|k| matches!(k, TokenKind::KwType)) {
            AttributeTarget::TypeAlias
        } else {
            method
        }
    }

    fn validate_attributes(&mut self, attrs: &[Attribute], target: AttributeTarget) {
        // `parse_trait` checks this when it knows whether the method has a body.
        if target != AttributeTarget::TraitMethod {
            self.validate_no_share(attrs, target);
            self.validate_cost_contracts(attrs, target);
            self.validate_may_panic(attrs, target);
        }
        self.validate_test_attributes(attrs, target);
        self.validate_allocation_limit(attrs, target);
        self.validate_derives(attrs, target);
        self.validate_must_end(attrs, target);
        self.validate_unstable(attrs, target);
        self.validate_field_name(attrs, target);
        for attr in attrs {
            if attr.name != UNSTABLE && !known_attributes().any(|known| known == attr.name) {
                self.report_unknown_attribute(attr);
            }
        }
    }

    fn attribute_target_label(&self, target: AttributeTarget) -> &'static str {
        match target {
            AttributeTarget::Function => "a function",
            AttributeTarget::AsyncFunction => "an `async` function",
            AttributeTarget::ExternFunction => "an `extern` function",
            AttributeTarget::IntrinsicFunction => "an `intrinsic` function",
            AttributeTarget::Method => "a method",
            AttributeTarget::TraitMethod => "a trait method signature",
            AttributeTarget::Struct => "a struct",
            AttributeTarget::Field => "a struct field",
            AttributeTarget::FieldWithoutName => "a field without a name",
            AttributeTarget::Enum => "an enum",
            AttributeTarget::Variant => "an enum variant",
            AttributeTarget::Trait => "a trait",
            AttributeTarget::Impl => "an impl block",
            AttributeTarget::Param => "a parameter",
            AttributeTarget::TypeAlias => "a type alias",
            AttributeTarget::RefinementType => "a refinement type",
            AttributeTarget::Const => "a const item",
            AttributeTarget::Effect => "an effect",
        }
    }

    fn parse_attributes(&mut self) -> Vec<Attribute> {
        let mut attrs = Vec::new();
        while self.at_kind(|k| matches!(k, TokenKind::Hash))
            && self
                .peek(1)
                .map(|token| matches!(token.kind, TokenKind::LBracket))
                .unwrap_or(false)
        {
            let start = self.current_span().start;
            self.bump(); // #
            self.bump(); // [
            let Some((name, _)) = self.expect_ident("E1094", "expected attribute name after '#['")
            else {
                self.recover_to_attribute_end();
                continue;
            };

            let mut args = Vec::new();
            if self.at_kind(|k| matches!(k, TokenKind::LParen)) {
                self.bump();
                while !self.at_kind(|k| matches!(k, TokenKind::RParen | TokenKind::Eof)) {
                    let arg_start = self.current_span().start;
                    if matches!(self.current().kind, TokenKind::Ident(_))
                        && self
                            .peek(1)
                            .map(|token| matches!(token.kind, TokenKind::Eq))
                            .unwrap_or(false)
                    {
                        let Some((arg_name, arg_name_span)) =
                            self.expect_ident("E1095", "expected attribute argument name")
                        else {
                            self.recover_to_next_attribute_argument();
                            continue;
                        };
                        self.bump(); // =
                        let Some(value) = self.parse_attribute_value() else {
                            self.recover_to_next_attribute_argument();
                            continue;
                        };
                        args.push(AttributeArg::Named {
                            name: arg_name,
                            value: value.clone(),
                            span: Span::new(arg_name_span.start, value.span.end),
                        });
                    } else if let Some(value) = self.parse_attribute_value() {
                        let _ = arg_start;
                        args.push(AttributeArg::Positional(value));
                    } else {
                        self.recover_to_next_attribute_argument();
                        continue;
                    }

                    if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                        self.bump();
                    } else {
                        break;
                    }
                }
                let _ = self.expect(
                    |k| matches!(k, TokenKind::RParen),
                    "E1095",
                    "expected ')' after attribute arguments",
                );
            }

            let close = match self.expect(
                |k| matches!(k, TokenKind::RBracket),
                "E1094",
                "expected ']' after attribute",
            ) {
                Some(span) => span,
                None => {
                    self.recover_to_attribute_end();
                    continue;
                }
            };
            attrs.push(Attribute {
                name,
                args,
                span: Span::new(start, close.end),
            });
        }
        attrs
    }

    /// The `Int` value of an integer attribute argument, `-` included.
    /// Attribute arguments are `Int`s, so a value outside `Int`'s range is
    /// `E0004`.
    fn attribute_int_value(
        &mut self,
        negative: bool,
        literal: &IntLiteralToken,
        span: Span,
    ) -> Option<i64> {
        let value = if negative {
            u64::try_from(literal.value)
                .ok()
                .and_then(|magnitude| 0i64.checked_sub_unsigned(magnitude))
        } else {
            i64::try_from(literal.value).ok()
        };
        if value.is_none() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0004",
                    format!(
                        "integer literal '{}{}' is out of range for an attribute argument (expected {}..={})",
                        if negative { "-" } else { "" },
                        literal.raw_text,
                        i64::MIN,
                        i64::MAX
                    ),
                    self.file,
                    span,
                )
                .with_help("attribute arguments are `Int` values"),
            );
        }
        value
    }

    fn parse_attribute_value(&mut self) -> Option<AttributeValue> {
        let token = self.current().clone();
        match token.kind {
            TokenKind::String(value) => {
                self.bump();
                Some(AttributeValue {
                    kind: AttributeValueKind::String(value),
                    span: token.span,
                })
            }
            TokenKind::Int(value) => {
                self.bump();
                let value = self.attribute_int_value(false, &value, token.span)?;
                Some(AttributeValue {
                    kind: AttributeValueKind::Int(value),
                    span: token.span,
                })
            }
            TokenKind::Minus => {
                let start = token.span.start;
                self.bump();
                let next = self.current().clone();
                match next.kind {
                    TokenKind::Int(value) => {
                        self.bump();
                        let span = Span::new(start, next.span.end);
                        let value = self.attribute_int_value(true, &value, span)?;
                        Some(AttributeValue {
                            kind: AttributeValueKind::Int(value),
                            span,
                        })
                    }
                    _ => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E1095",
                                "expected integer literal after '-' in attribute argument",
                                self.file,
                                next.span,
                            )
                            .with_help("use literals like -1 or 42 inside attribute arguments"),
                        );
                        None
                    }
                }
            }
            TokenKind::KwTrue => {
                self.bump();
                Some(AttributeValue {
                    kind: AttributeValueKind::Bool(BoolLiteral::True),
                    span: token.span,
                })
            }
            TokenKind::KwFalse => {
                self.bump();
                Some(AttributeValue {
                    kind: AttributeValueKind::Bool(BoolLiteral::False),
                    span: token.span,
                })
            }
            TokenKind::Ident(value) => {
                self.bump();
                Some(AttributeValue {
                    kind: AttributeValueKind::Ident(value),
                    span: token.span,
                })
            }
            // The kinds of `#[may_panic(..)]` with the name of a clause.
            TokenKind::KwRequires | TokenKind::KwEnsures | TokenKind::KwInvariant => {
                self.bump();
                let name = match token.kind {
                    TokenKind::KwRequires => "requires",
                    TokenKind::KwEnsures => "ensures",
                    _ => "invariant",
                };
                Some(AttributeValue {
                    kind: AttributeValueKind::Ident(name.to_string()),
                    span: token.span,
                })
            }
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1095",
                        "expected attribute argument value",
                        self.file,
                        token.span,
                    )
                    .with_help(
                        "use string, int, bool, or identifier values in attribute arguments",
                    ),
                );
                None
            }
        }
    }

    /// Goes to the next argument of an attribute, or to its `)`.
    fn recover_to_next_attribute_argument(&mut self) {
        while !self.at_kind(|k| matches!(k, TokenKind::Comma | TokenKind::RParen | TokenKind::Eof))
        {
            self.bump();
        }
        if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
            self.bump();
        }
    }

    fn recover_to_attribute_end(&mut self) {
        while !self.at_kind(|k| matches!(k, TokenKind::RBracket | TokenKind::Eof)) {
            self.bump();
        }
        if self.at_kind(|k| matches!(k, TokenKind::RBracket)) {
            self.bump();
        }
    }

    fn parse_function(
        &mut self,
        attrs: Vec<Attribute>,
        is_async: bool,
        is_unsafe: bool,
        start: usize,
        allow_self_receiver: bool,
        visibility: Visibility,
    ) -> Option<Function> {
        self.bump(); // fn
        let (name, _) = self.expect_ident("E1004", "expected function name")?;
        let (mut generics, effect_variables) = self.parse_function_generics();
        self.expect(
            |k| matches!(k, TokenKind::LParen),
            "E1005",
            "expected '(' after function name",
        )?;
        let params = self.parse_params(allow_self_receiver)?;
        // The attribute of a method or of an `async fn` has another error already.
        if !allow_self_receiver && !is_async {
            self.validate_test_parameters(&attrs, &params, &generics);
        }
        let ret_type = match (self.at_end_of_signature(), is_test(&attrs)) {
            (true, true) => TypeExpr {
                kind: TypeKind::Unit,
                span: self.previous_span(),
            },
            (true, false) => self.report_function_without_result(),
            (false, _) => {
                self.expect_return_arrow("expected '->' with function return type")?;
                self.parse_return_type()?
            }
        };
        self.parse_where_clause(&mut generics);
        let effects = self.parse_effects_clause()?;
        let capabilities = self.parse_capabilities_clause()?;

        let contract = self.parse_contract_clauses(is_async.then_some((
            "an `async fn` has no `decreases` clause",
            "put the recursion into a function without `async`",
        )))?;

        let body = self.parse_block()?;
        let body = self.with_measure(contract.measure, body);
        let span = Span::new(start, body.span.end);
        Some(Function {
            name,
            visibility,
            attrs,
            is_async,
            is_unsafe,
            is_extern: false,
            extern_abi: None,
            is_intrinsic: false,
            intrinsic_abi: None,
            is_total: false,
            is_default: false,
            is_const: false,
            generics,
            effect_variables,
            params,
            ret_type,
            effects,
            capabilities,
            requires: contract.requires,
            ensures: contract.ensures,
            requires_clause_count: contract.requires_count,
            ensures_clause_count: contract.ensures_count,
            body,
            span,
        })
    }

    /// The next token goes on after a result type. A test function needs none.
    fn at_end_of_signature(&self) -> bool {
        self.at_kind(|k| {
            matches!(
                k,
                TokenKind::LBrace
                    | TokenKind::KwEffects
                    | TokenKind::KwCapabilities
                    | TokenKind::KwRequires
                    | TokenKind::KwEnsures
            )
        }) || self.at_decreases()
    }

    /// The `requires`, `ensures` and `decreases` clauses in a head. Repeated clauses are
    /// a conjunction: each one is folded into a left-nested `&&` chain in source order, so
    /// none is dropped (#504). `no_measure` has the message and the help for a function
    /// that cannot have a `decreases` clause.
    fn parse_contract_clauses(
        &mut self,
        no_measure: Option<(&str, &str)>,
    ) -> Option<ContractClauses> {
        let mut found = ContractClauses::default();
        loop {
            if self.at_decreases() {
                match no_measure {
                    Some((reason, help)) => self.refuse_measure(reason, help)?,
                    None => self.parse_measure(&mut found.measure)?,
                }
                continue;
            }
            let is_requires = self.at_kind(|k| matches!(k, TokenKind::KwRequires));
            if !is_requires && !self.at_kind(|k| matches!(k, TokenKind::KwEnsures)) {
                return Some(found);
            }
            self.bump();
            let (clause, all, count) = match is_requires {
                true => (
                    self.parse_expr_before_block()?,
                    &mut found.requires,
                    &mut found.requires_count,
                ),
                false => (
                    self.parse_ensures_clause()?,
                    &mut found.ensures,
                    &mut found.ensures_count,
                ),
            };
            *all = Some(conjoin_contract_clause(all.take(), clause));
            *count += 1;
        }
    }

    fn parse_extern_function(
        &mut self,
        attrs: Vec<Attribute>,
        visibility: Visibility,
    ) -> Option<Function> {
        let start = self.current_span().start;
        self.bump(); // extern
        let abi_token = self.current().clone();
        let abi = match abi_token.kind {
            TokenKind::String(abi) => {
                self.bump();
                abi
            }
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1063",
                        "expected ABI string after `extern` (for example `extern \"C\" fn ...;`)",
                        self.file,
                        abi_token.span,
                    )
                    .with_help("use `extern \"C\" fn name(...) -> Ret;` for C ABI declarations"),
                );
                return None;
            }
        };

        if !self.at_kind(|k| matches!(k, TokenKind::KwFn)) {
            self.diagnostics.push(Diagnostic::error(
                "E1064",
                "expected `fn` after extern ABI declaration",
                self.file,
                self.current_span(),
            ));
            return None;
        }
        self.bump(); // fn

        let (name, _) = self.expect_ident("E1004", "expected function name")?;
        let (generics, effect_variables) = self.parse_function_generics();
        if !generics.is_empty() || !effect_variables.is_empty() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1065",
                    "extern function declarations cannot declare generic parameters",
                    self.file,
                    self.previous_span(),
                )
                .with_help("declare concrete C ABI parameter and return types"),
            );
        }
        self.expect(
            |k| matches!(k, TokenKind::LParen),
            "E1005",
            "expected '(' after function name",
        )?;
        let params = self.parse_params(false)?;
        self.expect_return_arrow("expected '->' with function return type")?;
        let ret_type = self.parse_return_type()?;
        let signature_end = self.previous_span().end;

        // Foreign code is opaque to effect analysis, so every extern
        // declaration states its effects. `effects { }` declares a pure
        // C function; callers inherit whatever is declared here.
        let effects_declared = self.at_kind(|k| matches!(k, TokenKind::KwEffects));
        let effects = self.parse_effects_clause()?;
        if !effects_declared {
            self.diagnostics.push(
                Diagnostic::error(
                    "E2010",
                    format!(
                        "extern function '{}' must declare its effects",
                        name
                    ),
                    self.file,
                    Span::new(start, signature_end),
                )
                .with_help(
                    "add `effects { ... }` naming what the C function does (for example `effects { io }` for `puts`), or `effects { }` if it has no side effects",
                ),
            );
        }

        self.refuse_extern_clause();
        let contract = self.parse_contract_clauses(Some((
            "an `extern` function has no body in Liyana, so it cannot have a `decreases` clause",
            "remove the clause; the compiler does not know whether C code ends",
        )))?;
        self.refuse_extern_clause();

        let semi = self.expect(
            |k| matches!(k, TokenKind::Semi),
            "E1067",
            "expected ';' after extern function declaration",
        )?;
        let span = Span::new(start, semi.end);
        Some(Function {
            name,
            visibility,
            attrs,
            is_async: false,
            is_unsafe: false,
            is_extern: true,
            extern_abi: Some(abi),
            is_intrinsic: false,
            intrinsic_abi: None,
            is_total: false,
            is_default: false,
            is_const: false,
            generics,
            effect_variables,
            params,
            ret_type,
            effects,
            capabilities: Vec::new(),
            requires: contract.requires,
            ensures: contract.ensures,
            requires_clause_count: contract.requires_count,
            ensures_clause_count: contract.ensures_count,
            body: Block {
                stmts: Vec::new(),
                tail: None,
                span: Span::new(semi.start, semi.end),
            },
            span,
        })
    }

    /// The one `effects` clause of an `extern` declaration comes before its contract, and it
    /// has no `capabilities`. The rest of the declaration is skipped after another clause.
    fn refuse_extern_clause(&mut self) {
        if !self.at_kind(|k| matches!(k, TokenKind::KwEffects | TokenKind::KwCapabilities)) {
            return;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E1066",
                "extern function declarations cannot have capabilities or a second effects clause",
                self.file,
                self.current_span(),
            )
            .with_help("declare `extern` signatures with one `effects { ... }` clause, and `requires` and `ensures` after it; callers hold the capabilities"),
        );
        while !self.at_kind(|k| matches!(k, TokenKind::Semi | TokenKind::Eof)) {
            self.bump();
        }
    }

    fn parse_intrinsic_function(
        &mut self,
        attrs: Vec<Attribute>,
        visibility: Visibility,
    ) -> Option<Function> {
        let start = self.current_span().start;
        self.bump(); // intrinsic

        if !self.at_kind(|k| matches!(k, TokenKind::KwFn)) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1093",
                    "expected `fn` after `intrinsic`",
                    self.file,
                    self.current_span(),
                )
                .with_help("declare intrinsics as `intrinsic fn name(...) -> Ret;`"),
            );
            return None;
        }
        self.bump(); // fn

        let (name, _) = self.expect_ident("E1004", "expected function name")?;
        let (generics, effect_variables) = self.parse_function_generics();

        self.expect(
            |k| matches!(k, TokenKind::LParen),
            "E1005",
            "expected '(' after function name",
        )?;
        let params = self.parse_params(false)?;
        self.expect_return_arrow("expected '->' with function return type")?;
        let ret_type = self.parse_return_type()?;
        let effects = self.parse_effects_clause()?;
        let capabilities = self.parse_capabilities_clause()?;

        let clauses = self.current_span();
        let contract = self.parse_contract_clauses(Some((
            "an `intrinsic` function has no body in Liyana, so it cannot have a `decreases` clause",
            "remove the clause",
        )))?;
        if contract.requires.is_some() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1093",
                    "an `intrinsic` declaration cannot have a `requires` clause",
                    self.file,
                    clauses,
                )
                .with_help("move the clause to the function that calls the intrinsic function"),
            );
        }

        if self.at_kind(|k| matches!(k, TokenKind::LBrace)) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1093",
                    "intrinsic declarations cannot have function bodies",
                    self.file,
                    self.current_span(),
                )
                .with_help("declare intrinsics as `intrinsic fn name(...) -> Ret;`"),
            );
            let _ = self.parse_block();
            return None;
        }

        let semi = self.expect(
            |k| matches!(k, TokenKind::Semi),
            "E1093",
            "expected ';' after intrinsic declaration",
        )?;
        let span = Span::new(start, semi.end);
        Some(Function {
            name,
            visibility,
            attrs,
            is_async: false,
            is_unsafe: false,
            is_extern: false,
            extern_abi: None,
            is_intrinsic: true,
            intrinsic_abi: Some("runtime".to_string()),
            is_total: false,
            is_default: false,
            is_const: false,
            generics,
            effect_variables,
            params,
            ret_type,
            effects,
            capabilities,
            requires: None,
            ensures: contract.ensures,
            requires_clause_count: 0,
            ensures_clause_count: contract.ensures_count,
            body: Block {
                stmts: Vec::new(),
                tail: None,
                span: Span::new(semi.start, semi.end),
            },
            span,
        })
    }
    fn parse_struct(&mut self, attrs: Vec<Attribute>, visibility: Visibility) -> Option<StructDef> {
        let start = self.current_span().start;
        self.bump(); // struct
        let (name, _) = self.expect_ident("E1010", "expected struct name")?;
        let mut generics = self.parse_generics();
        // `struct S(Int, Bool);`, where the `where` clause is after the fields.
        if self.at_kind(|k| matches!(k, TokenKind::LParen)) {
            return self.parse_tuple_or_unit_struct(start, name, attrs, visibility, generics);
        }
        self.parse_where_clause(&mut generics);
        // `struct S;`
        if self.at_kind(|k| matches!(k, TokenKind::Semi)) {
            return self.parse_tuple_or_unit_struct(start, name, attrs, visibility, generics);
        }
        self.expect(
            |k| matches!(k, TokenKind::LBrace),
            "E1011",
            "expected '{', '(' or ';' after struct name",
        )?;
        let mut fields = Vec::new();
        while !self.at_kind(|k| matches!(k, TokenKind::RBrace)) {
            let field_start = self.current_span().start;
            let field_attrs = self.parse_attributes();
            self.validate_attributes(&field_attrs, AttributeTarget::Field);
            let field_visibility = self.parse_visibility_modifier();
            let (field_name, _) = self.expect_ident("E1012", "expected field name")?;
            self.expect(
                |k| matches!(k, TokenKind::Colon),
                "E1013",
                "expected ':' after field name",
            )?;
            let ty = self.parse_type()?;
            let mut field_end = ty.span.end;
            let default_value = if self.at_kind(|k| matches!(k, TokenKind::Eq)) {
                self.bump();
                let expr = self.parse_expr()?;
                field_end = expr.span.end;
                Some(expr)
            } else {
                None
            };
            fields.push(Field {
                name: field_name,
                visibility: field_visibility,
                attrs: field_attrs,
                ty,
                default_value,
                span: Span::new(field_start, field_end),
            });
            if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                self.bump();
            } else {
                break;
            }
        }
        let close = self.expect(
            |k| matches!(k, TokenKind::RBrace),
            "E1014",
            "expected '}' after struct fields",
        )?;
        self.check_written_names(&fields);

        let invariant = if self.at_kind(|k| matches!(k, TokenKind::KwInvariant)) {
            self.bump();
            Some(self.parse_expr_in(BraceContext::Invariant)?)
        } else {
            None
        };

        Some(StructDef {
            name,
            shape: StructShape::Named,
            visibility,
            attrs,
            generics,
            fields,
            invariant,
            span: Span::new(start, close.end),
        })
    }

    /// `struct S;` (no fields) or `struct S(T, U);` (fields `0`, `1`, ...),
    /// after the name and generics.
    fn parse_tuple_or_unit_struct(
        &mut self,
        start: usize,
        name: String,
        attrs: Vec<Attribute>,
        visibility: Visibility,
        mut generics: Vec<GenericParam>,
    ) -> Option<StructDef> {
        let mut fields = Vec::new();
        let shape = if self.at_kind(|k| matches!(k, TokenKind::LParen)) {
            self.bump();
            while !self.at_kind(|k| matches!(k, TokenKind::RParen)) {
                let field_start = self.current_span().start;
                let field_attrs = self.parse_attributes();
                self.validate_attributes(&field_attrs, AttributeTarget::FieldWithoutName);
                let field_visibility = self.parse_tuple_field_visibility();
                let ty = self.parse_type()?;
                fields.push(Field {
                    name: fields.len().to_string(),
                    visibility: field_visibility,
                    attrs: field_attrs,
                    span: Span::new(field_start, ty.span.end),
                    ty,
                    default_value: None,
                });
                if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect(
                |k| matches!(k, TokenKind::RParen),
                "E1014",
                "expected ')' after tuple struct fields",
            )?;
            if fields.is_empty() {
                let span = self.previous_span();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1011",
                        "a tuple struct needs at least one field",
                        self.file,
                        span,
                    )
                    .with_help("write `struct S;` for a struct without fields"),
                );
            }
            StructShape::Tuple
        } else {
            StructShape::Unit
        };
        self.parse_where_clause(&mut generics);
        let invariant = if self.at_kind(|k| matches!(k, TokenKind::KwInvariant)) {
            self.bump();
            Some(self.parse_expr()?)
        } else {
            None
        };
        let semi = self.expect(
            |k| matches!(k, TokenKind::Semi),
            "E1014",
            "expected ';' after a tuple or unit struct",
        )?;
        Some(StructDef {
            name,
            shape,
            visibility,
            attrs,
            generics,
            fields,
            invariant,
            span: Span::new(start, semi.end),
        })
    }

    fn parse_enum(&mut self, attrs: Vec<Attribute>, visibility: Visibility) -> Option<EnumDef> {
        let start = self.current_span().start;
        self.bump(); // enum
        let (name, _) = self.expect_ident("E1015", "expected enum name")?;
        let mut generics = self.parse_generics();
        self.parse_where_clause(&mut generics);
        self.expect(
            |k| matches!(k, TokenKind::LBrace),
            "E1016",
            "expected '{' after enum name",
        )?;
        let mut variants = Vec::new();
        while !self.at_kind(|k| matches!(k, TokenKind::RBrace)) {
            let var_start = self.current_span().start;
            let variant_attrs = self.parse_attributes();
            self.validate_attributes(&variant_attrs, AttributeTarget::Variant);
            let (var_name, _) = self.expect_ident("E1017", "expected enum variant name")?;
            let payload = if self.at_kind(|k| matches!(k, TokenKind::LParen)) {
                // `V(A)` carries one payload; `V(A, B, ..)` carries the tuple
                // `(A, B, ..)`.
                let open = self.current_span();
                self.bump();
                let mut items = vec![self.parse_type()?];
                while self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                    self.bump();
                    if self.at_kind(|k| matches!(k, TokenKind::RParen)) {
                        break;
                    }
                    items.push(self.parse_type()?);
                }
                let close = self.expect(
                    |k| matches!(k, TokenKind::RParen),
                    "E1018",
                    "expected ')' after variant payload types",
                )?;
                if items.len() == 1 {
                    items.pop()
                } else {
                    Some(TypeExpr {
                        kind: TypeKind::Named {
                            name: TUPLE_INTERNAL_NAME.to_string(),
                            args: items,
                        },
                        span: Span::new(open.start, close.end),
                    })
                }
            } else if self.at_kind(|k| matches!(k, TokenKind::LBrace)) {
                Some(self.parse_struct_variant_payload(&name, &var_name, &generics, visibility)?)
            } else {
                None
            };
            let end = payload
                .as_ref()
                .map(|p| p.span.end)
                .unwrap_or(self.previous_span().end);
            variants.push(VariantDef {
                name: var_name,
                attrs: variant_attrs,
                payload,
                span: Span::new(var_start, end),
            });
            if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                self.bump();
            } else {
                break;
            }
        }
        let close = self.expect(
            |k| matches!(k, TokenKind::RBrace),
            "E1019",
            "expected '}' after enum variants",
        )?;
        Some(EnumDef {
            name,
            visibility,
            attrs,
            generics,
            variants,
            span: Span::new(start, close.end),
        })
    }

    /// `Variant { a: A, b: B }` in an enum: the fields become the hidden
    /// payload struct `Enum__Variant` (generic over the enum's parameters),
    /// emitted after the enum, and the variant carries one value of it.
    fn parse_struct_variant_payload(
        &mut self,
        enum_name: &str,
        variant_name: &str,
        generics: &[GenericParam],
        visibility: Visibility,
    ) -> Option<TypeExpr> {
        let open = self.current_span();
        self.bump(); // {
        let mut fields = Vec::new();
        while !self.at_kind(|k| matches!(k, TokenKind::RBrace)) {
            let start = self.current_span().start;
            let attrs = self.parse_attributes();
            self.validate_attributes(&attrs, AttributeTarget::Field);
            let (field_name, _) =
                self.expect_ident("E1012", "expected field name in struct-like variant")?;
            self.expect(
                |k| matches!(k, TokenKind::Colon),
                "E1013",
                "expected ':' after variant field name",
            )?;
            let ty = self.parse_type()?;
            let span = Span::new(start, ty.span.end);
            fields.push(Field {
                name: field_name,
                visibility: Visibility::Public,
                attrs,
                ty,
                default_value: None,
                span,
            });
            if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                self.bump();
            } else {
                break;
            }
        }
        let close = self.expect(
            |k| matches!(k, TokenKind::RBrace),
            "E1019",
            "expected '}' after variant fields",
        )?;
        self.check_written_names(&fields);
        let span = Span::new(open.start, close.end);
        let struct_name = struct_variant_payload_name(enum_name, variant_name);
        self.pending_items.push(Item::Struct(StructDef {
            name: struct_name.clone(),
            shape: StructShape::Named,
            visibility,
            attrs: Vec::new(),
            generics: generics.to_vec(),
            fields,
            invariant: None,
            span,
        }));
        Some(TypeExpr {
            kind: TypeKind::Named {
                name: struct_name,
                args: generics
                    .iter()
                    .map(|generic| TypeExpr {
                        kind: TypeKind::Named {
                            name: generic.name.clone(),
                            args: Vec::new(),
                        },
                        span,
                    })
                    .collect(),
            },
            span,
        })
    }

    fn parse_trait(&mut self, attrs: Vec<Attribute>, visibility: Visibility) -> Option<TraitDef> {
        let start = self.current_span().start;
        self.bump(); // trait
        let (name, _) = self.expect_ident("E1053", "expected trait name")?;
        let mut generics = self.parse_generics();
        let supertraits = self.parse_supertraits();
        self.parse_where_clause(&mut generics);
        if self.at_kind(|k| matches!(k, TokenKind::Semi)) {
            // Marker trait: `trait Name[T];`.
            let end = self.current_span().end;
            self.bump();
            return Some(TraitDef {
                name,
                visibility,
                attrs,
                generics,
                supertraits,
                types: Vec::new(),
                methods: Vec::new(),
                span: Span::new(start, end),
            });
        }

        self.expect(
            |k| matches!(k, TokenKind::LBrace),
            "E1054",
            "expected ';' or '{' after trait declaration",
        )?;
        let mut types = Vec::new();
        let mut methods = Vec::new();
        while !self.at_kind(|k| matches!(k, TokenKind::RBrace | TokenKind::Eof)) {
            if self.at_container_terminator() {
                // A module-level item inside a trait block means the closing `}`
                // is missing; stop here so the item is parsed at module scope.
                break;
            }
            let member_index = self.index;
            let method_start = self.current_span().start;
            let method_attrs = self.parse_attributes();
            let visibility_span = self.current_span();
            let method_visibility = self.parse_visibility_modifier();
            let target = self.member_target(AttributeTarget::TraitMethod);
            self.validate_attributes(&method_attrs, target);
            if self.at_container_terminator() {
                break;
            }
            if self.at_kind(|k| matches!(k, TokenKind::KwType)) {
                self.refuse_visibility_of_type(method_visibility, visibility_span);
                match self.parse_associated_type(method_attrs, false) {
                    Some(ty) => types.push(ty),
                    None => self.recover_member(member_index),
                }
                continue;
            }
            if self.at_kind(|k| matches!(k, TokenKind::KwConst)) {
                match self.parse_const(method_attrs, false) {
                    Some(value) => methods.push(Function {
                        visibility: method_visibility,
                        is_default: value.body.tail.is_some(),
                        ..value
                    }),
                    None => self.recover_member(member_index),
                }
                continue;
            }
            if self.at_total_modifier() {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1371",
                        "`total` is not supported on trait method signatures",
                        self.file,
                        self.current_span(),
                    )
                    .with_help(
                        "remove `total`; mark the implementing method `total` instead, which makes direct calls to it total",
                    )
                    .with_fix(SuggestedFix {
                        message: "remove `total`".to_string(),
                        replacement: Some(String::new()),
                        start: Some(self.current_span().start),
                        end: self.peek(1).map(|next| next.span.start), confidence: Confidence::Certain, }),
                );
                self.bump();
            }
            let mut is_async = false;
            let mut is_unsafe = false;
            if self.at_kind(|k| matches!(k, TokenKind::KwAsync)) {
                self.bump();
                is_async = true;
            }
            if self.at_kind(|k| matches!(k, TokenKind::KwUnsafe)) {
                self.bump();
                is_unsafe = true;
            }
            if !self.at_kind(|k| matches!(k, TokenKind::KwFn)) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1082",
                        "expected trait method signature (`fn`, `async fn`, or `unsafe fn`) in trait block",
                        self.file,
                        self.current_span(),
                    )
                    .with_help(
                        "define methods like `fn name(...) -> Ret;`, or with a default body, inside trait blocks",
                    ),
                );
                self.recover_member(member_index);
                continue;
            }
            if let Some(method) = self.parse_trait_method_signature(
                method_attrs,
                is_async,
                is_unsafe,
                method_start,
                method_visibility,
            ) {
                let target = if method.is_default {
                    AttributeTarget::Method
                } else {
                    AttributeTarget::TraitMethod
                };
                self.validate_no_share(&method.attrs, target);
                self.validate_cost_contracts(&method.attrs, target);
                self.validate_may_panic(&method.attrs, target);
                methods.push(method);
            } else {
                self.recover_member(member_index);
            }
        }
        let close = self.expect(
            |k| matches!(k, TokenKind::RBrace),
            "E1086",
            "expected '}' after trait block",
        )?;
        Some(TraitDef {
            name,
            visibility,
            attrs,
            generics,
            supertraits,
            types,
            methods,
            span: Span::new(start, close.end),
        })
    }

    /// `: Shape + util.Named + Convert[T, Int]` after the type parameters of a
    /// trait.
    fn parse_supertraits(&mut self) -> Vec<Supertrait<TypeExpr>> {
        let mut supertraits = Vec::new();
        if !self.at_kind(|k| matches!(k, TokenKind::Colon)) {
            return supertraits;
        }
        self.bump();
        loop {
            let Some((mut name, span)) =
                self.expect_ident("E1059", "expected the name of a trait after ':'")
            else {
                return supertraits;
            };
            let Some(mut end) = self.parse_module_path(&mut name, span.end) else {
                return supertraits;
            };
            let mut args = Vec::new();
            if self.at_kind(|k| matches!(k, TokenKind::LBracket)) {
                self.bump();
                while !self.at_kind(|k| matches!(k, TokenKind::RBracket)) {
                    let Some(arg) = self.parse_type() else {
                        break;
                    };
                    args.push(arg);
                    if !self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                        break;
                    }
                    self.bump();
                }
                let close = self.expect(
                    |k| matches!(k, TokenKind::RBracket),
                    "E1028",
                    "expected ']' after type arguments",
                );
                let Some(close) = close else {
                    return supertraits;
                };
                end = close.end;
            }
            supertraits.push(Supertrait {
                name,
                args,
                span: Span::new(span.start, end),
            });
            if !self.at_kind(|k| matches!(k, TokenKind::Plus)) {
                return supertraits;
            }
            self.bump();
        }
    }

    fn parse_impl(&mut self, attrs: Vec<Attribute>, visibility: Visibility) -> Option<ImplDef> {
        let start = self.current_span().start;
        self.bump(); // impl
        let mut generics = self.parse_generics();
        let mut head_ty = self.parse_type()?;
        if self.at_kind(|k| matches!(k, TokenKind::KwFor)) {
            head_ty = self.recover_impl_trait_for(head_ty)?;
        }
        let head = head_ty.span;
        self.parse_where_clause(&mut generics);
        if self.at_kind(|k| matches!(k, TokenKind::LBrace)) {
            self.bump();
            let mut types: Vec<AssociatedType<TypeExpr>> = Vec::new();
            let mut methods = Vec::new();
            while !self.at_kind(|k| matches!(k, TokenKind::RBrace | TokenKind::Eof)) {
                if self.at_container_terminator() {
                    break;
                }
                let member_index = self.index;
                let method_start = self.current_span().start;
                let method_attrs = self.parse_attributes();
                let visibility_span = self.current_span();
                let method_visibility = self.parse_visibility_modifier();
                let target = self.member_target(AttributeTarget::Method);
                self.validate_attributes(&method_attrs, target);
                if self.at_container_terminator() {
                    break;
                }
                if self.at_kind(|k| matches!(k, TokenKind::KwType)) {
                    self.refuse_visibility_of_type(method_visibility, visibility_span);
                    match self.parse_associated_type(method_attrs, true) {
                        Some(ty) => types.push(ty),
                        None => self.recover_member(member_index),
                    }
                    continue;
                }
                if self.at_kind(|k| matches!(k, TokenKind::KwConst)) {
                    match self.parse_const(method_attrs, true) {
                        Some(value) => methods.push(Function {
                            visibility: method_visibility,
                            ..value
                        }),
                        None => self.recover_member(member_index),
                    }
                    continue;
                }
                let total = self.parse_total_modifier("method");
                let mut is_async = false;
                let mut is_unsafe = false;
                if self.at_kind(|k| matches!(k, TokenKind::KwAsync)) {
                    self.bump();
                    is_async = true;
                }
                if self.at_kind(|k| matches!(k, TokenKind::KwUnsafe)) {
                    self.bump();
                    is_unsafe = true;
                }
                if !self.at_kind(|k| matches!(k, TokenKind::KwFn)) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E1082",
                            "expected method declaration (`fn`, `async fn`, or `unsafe fn`) in impl block",
                            self.file,
                            self.current_span(),
                        )
                        .with_help("define methods inside `impl Type { ... }` blocks"),
                    );
                    self.recover_member(member_index);
                    continue;
                }
                if let Some(method) = self.parse_function(
                    method_attrs,
                    is_async,
                    is_unsafe,
                    method_start,
                    true,
                    method_visibility,
                ) {
                    for param in &method.generics {
                        let is_repeated = generics.iter().any(|it| it.name == param.name);
                        self.refuse_repeated_name(
                            is_repeated,
                            "type parameter",
                            &param.name,
                            param.span,
                        );
                    }
                    methods.push(with_total(method, total));
                } else {
                    self.recover_member(member_index);
                }
            }
            let close = self.expect(
                |k| matches!(k, TokenKind::RBrace),
                "E1086",
                "expected '}' after impl block",
            )?;
            let (head_name, head_args) = match &head_ty.kind {
                TypeKind::Named { name, args } => (name.clone(), args.clone()),
                TypeKind::DynTrait { .. }
                | TypeKind::WithEffects { .. }
                | TypeKind::Unit
                | TypeKind::Hole => {
                    self.diagnostics.push(Diagnostic::error(
                        "E1087",
                        "impl target must be a named type",
                        self.file,
                        head_ty.span,
                    ));
                    ("<?>".to_string(), Vec::new())
                }
            };
            if !head_args.is_empty() {
                return Some(ImplDef {
                    trait_name: head_name,
                    generics,
                    visibility,
                    attrs,
                    trait_args: head_args,
                    target: None,
                    types,
                    methods,
                    is_inherent: false,
                    head,
                    has_block: true,
                    span: Span::new(start, close.end),
                });
            }
            return Some(ImplDef {
                trait_name: head_name,
                generics,
                visibility,
                attrs,
                trait_args: Vec::new(),
                target: Some(head_ty),
                types,
                methods,
                is_inherent: true,
                head,
                has_block: true,
                span: Span::new(start, close.end),
            });
        }

        let (trait_name, trait_args) = match head_ty.kind {
            TypeKind::Named { name, args } => (name, args),
            TypeKind::DynTrait { .. }
            | TypeKind::WithEffects { .. }
            | TypeKind::Unit
            | TypeKind::Hole => {
                self.diagnostics.push(Diagnostic::error(
                    "E1055",
                    "expected trait name after impl",
                    self.file,
                    head_ty.span,
                ));
                return None;
            }
        };

        let end = self
            .expect(
                |k| matches!(k, TokenKind::Semi),
                "E1058",
                "expected ';' after impl declaration",
            )?
            .end;
        Some(ImplDef {
            trait_name,
            generics,
            visibility,
            attrs,
            trait_args,
            target: None,
            types: Vec::new(),
            methods: Vec::new(),
            is_inherent: false,
            head,
            has_block: false,
            span: Span::new(start, end),
        })
    }

    /// `type Item = Int`, before the `;` or the `where`.
    fn parse_type_alias_head(&mut self) -> Option<(String, Vec<GenericParam>, TypeExpr)> {
        self.bump(); // type
        let (alias_name, _) = self.expect_ident("E1075", "expected alias name after `type`")?;
        let generics = self.parse_generics();
        self.expect(
            |k| matches!(k, TokenKind::Eq),
            "E1076",
            "expected '=' in type alias declaration",
        )?;
        Some((alias_name, generics, self.parse_type()?))
    }

    fn finish_type_alias(
        &mut self,
        start: usize,
        attrs: Vec<Attribute>,
        alias_name: String,
        generics: Vec<GenericParam>,
        target_ty: TypeExpr,
    ) -> Option<Function> {
        let semi = self.expect(
            |k| matches!(k, TokenKind::Semi),
            "E1077",
            "expected ';' after type alias declaration",
        )?;

        Some(Function {
            name: encode_internal_type_alias(&alias_name),
            visibility: Visibility::Private,
            attrs,
            is_async: false,
            is_unsafe: false,
            is_extern: false,
            extern_abi: None,
            is_intrinsic: false,
            intrinsic_abi: None,
            is_total: false,
            is_default: false,
            is_const: false,
            generics,
            effect_variables: Vec::new(),
            params: Vec::new(),
            ret_type: target_ty,
            effects: Vec::new(),
            capabilities: Vec::new(),
            requires: None,
            ensures: None,
            requires_clause_count: 0,
            ensures_clause_count: 0,
            body: Block {
                stmts: Vec::new(),
                tail: None,
                span: Span::new(semi.start, semi.end),
            },
            span: Span::new(start, semi.end),
        })
    }

    /// `E1084`: `pub type Item;`.
    fn refuse_visibility_of_type(&mut self, visibility: Visibility, span: Span) {
        if visibility == Visibility::Private {
            return;
        }
        let end = self.current_span().start;
        let error = Diagnostic::error(
            "E1084",
            "an associated type has no visibility of its own",
            self.file,
            span,
        );
        let error = error
            .with_help("remove the modifier: everything that sees the trait sees its types")
            .with_fix(SuggestedFix {
                message: "remove the modifier".to_string(),
                replacement: Some(String::new()),
                start: Some(span.start),
                end: Some(end),
                confidence: Confidence::Certain,
            });
        self.diagnostics.push(error);
    }

    /// `type Item: Show;` of a trait, or `type Item = Int;` of an `impl`.
    fn parse_associated_type(
        &mut self,
        attrs: Vec<Attribute>,
        in_impl: bool,
    ) -> Option<AssociatedType<TypeExpr>> {
        let start = self.current_span().start;
        self.bump(); // type
        let (name, name_span) = self.expect_ident(
            "E1075",
            "expected the name of an associated type after `type`",
        )?;
        if self.at_kind(|k| matches!(k, TokenKind::LBracket)) {
            let span = Span::new(name_span.start, self.current_span().end);
            self.report_type_form(
                "an associated type cannot have type parameters",
                "give the trait another type parameter instead",
                span,
            );
            return None;
        }
        let mut bounds = Vec::new();
        let mut ty = None;
        if self.at_kind(|k| matches!(k, TokenKind::Colon)) {
            let colon = self.current_span();
            self.bump();
            let parsed = self.parse_bounds("expected a trait after ':'");
            if in_impl {
                self.report_type_form(
                    "a type in an `impl` cannot have bounds",
                    &format!("write `type {name} = ..;`, and the bounds in the trait"),
                    colon,
                );
                return None;
            }
            if let Some((.., span)) = parsed.items.first() {
                self.report_type_form(
                    "the bound of an associated type cannot say what the types of the trait are",
                    "write only the name of the trait",
                    *span,
                );
                return None;
            }
            bounds = parsed.names;
        }
        if in_impl {
            self.expect(
                |k| matches!(k, TokenKind::Eq),
                "E1076",
                "expected '=' and a type after the name of an associated type",
            )?;
            ty = Some(self.parse_type()?);
        } else if self.at_kind(|k| matches!(k, TokenKind::Eq)) {
            self.report_type_form(
                "an associated type cannot have a default type",
                &format!("write `type {name};` here, and `type {name} = ..;` in each `impl`"),
                self.current_span(),
            );
            return None;
        }
        let semi = self.expect(
            |k| matches!(k, TokenKind::Semi),
            "E1077",
            "expected ';' after an associated type",
        )?;
        Some(AssociatedType {
            name,
            attrs,
            bounds,
            ty,
            name_span,
            span: Span::new(start, semi.end),
        })
    }

    /// `E1084`: an associated type in a form that the language does not have.
    fn report_type_form(&mut self, message: &str, help: &str, span: Span) {
        self.diagnostics
            .push(Diagnostic::error("E1084", message, self.file, span).with_help(help));
    }

    fn parse_const_item(&mut self, attrs: Vec<Attribute>) -> Option<Function> {
        let func = self.parse_const(attrs, true)?;
        Some(Function {
            name: encode_internal_const(&func.name),
            is_const: false,
            ..func
        })
    }

    /// `const NAME: Type = value;`. In a trait the value can be missing.
    fn parse_const(&mut self, attrs: Vec<Attribute>, needs_value: bool) -> Option<Function> {
        let start = self.current_span().start;
        self.bump(); // const
        let (const_name, _) = self.expect_ident("E1078", "expected constant name after `const`")?;
        self.expect(
            |k| matches!(k, TokenKind::Colon),
            "E1079",
            "expected ':' after const name",
        )?;
        let const_ty = self.parse_type()?;
        let mut value = None;
        if needs_value || !self.at_kind(|k| matches!(k, TokenKind::Semi)) {
            self.expect(
                |k| matches!(k, TokenKind::Eq),
                "E1080",
                "expected '=' in const declaration",
            )?;
            value = Some(self.parse_expr()?);
        }
        let semi = self.expect(
            |k| matches!(k, TokenKind::Semi),
            "E1081",
            "expected ';' after const declaration",
        )?;
        let value_span = value.as_ref().map_or(semi, |value| value.span);

        Some(Function {
            name: const_name,
            visibility: Visibility::Private,
            attrs,
            is_async: false,
            is_unsafe: false,
            is_extern: false,
            extern_abi: None,
            is_intrinsic: false,
            intrinsic_abi: None,
            is_total: false,
            is_default: false,
            is_const: true,
            generics: Vec::new(),
            effect_variables: Vec::new(),
            params: Vec::new(),
            ret_type: const_ty,
            effects: Vec::new(),
            capabilities: Vec::new(),
            requires: None,
            ensures: None,
            requires_clause_count: 0,
            ensures_clause_count: 0,
            body: Block {
                stmts: Vec::new(),
                tail: value.map(Box::new),
                span: value_span,
            },
            span: Span::new(start, semi.end),
        })
    }

    /// The type parameters of a function, and its effect variables.
    fn parse_function_generics(&mut self) -> (Vec<GenericParam>, Vec<EffectName>) {
        if !self.at_kind(|k| matches!(k, TokenKind::LBracket)) {
            return (Vec::new(), Vec::new());
        }
        self.bump();
        let mut params = Vec::new();
        let mut effects = Vec::new();
        while !self.at_kind(|k| matches!(k, TokenKind::RBracket)) {
            if self.at_effect_variable() {
                let effect = self.parse_effect_variable();
                let is_repeated = effects.iter().any(|it: &EffectName| it.name == effect.name)
                    || params
                        .iter()
                        .any(|it: &GenericParam| it.name == effect.name);
                let (name, span) = (&effect.name, effect.span);
                self.refuse_repeated_name(is_repeated, "effect variable", name, span);
                effects.push(effect);
            } else if let Some((name, span)) =
                self.expect_ident("E1020", "expected generic parameter")
            {
                let mut bounds = ParsedBounds::default();
                if self.at_kind(|k| matches!(k, TokenKind::Colon)) {
                    self.bump();
                    bounds = self.parse_bounds("expected trait bound after ':'");
                }
                let is_repeated = params.iter().any(|p: &GenericParam| p.name == name)
                    || effects.iter().any(|it: &EffectName| it.name == name);
                self.refuse_repeated_name(is_repeated, "type parameter", &name, span);
                let mut param = GenericParam {
                    name,
                    bounds: std::mem::take(&mut bounds.names),
                    items: Vec::new(),
                    span,
                };
                let items = bounds.items_of(named_type(&param.name, span));
                param
                    .items
                    .extend(Some(items).filter(|it| !it.equal.is_empty()));
                params.push(param);
            } else {
                break;
            }
            if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                self.bump();
            } else {
                break;
            }
        }
        let _ = self.expect(
            |k| matches!(k, TokenKind::RBracket),
            "E1021",
            "expected ']' after generic parameters",
        );
        (params, effects)
    }

    /// `Show + Iterator[Item = Int]`
    fn parse_bounds(&mut self, message: &str) -> ParsedBounds {
        let mut bounds = ParsedBounds::default();
        while let Some((mut bound, span)) = self.expect_ident("E1059", message) {
            if self.parse_module_path(&mut bound, span.end).is_none() {
                break;
            }
            let has_items = self.at_kind(|k| matches!(k, TokenKind::LBracket))
                && matches!(self.kind_after(1), Some(TokenKind::Ident(_)))
                && matches!(self.kind_after(2), Some(TokenKind::Eq | TokenKind::Colon));
            let is_parsed = if has_items {
                self.parse_equal_items(&bound, &mut bounds)
            } else if self.at_kind(|k| matches!(k, TokenKind::LBracket)) {
                self.refuse_type_args_of_bound(&bound)
            } else {
                Some(())
            };
            if is_parsed.is_none() {
                break;
            }
            if !bounds.names.contains(&bound) {
                bounds.names.push(bound);
            }
            if self.at_kind(|k| matches!(k, TokenKind::Plus)) {
                self.bump();
            } else {
                break;
            }
        }
        bounds
    }

    /// `E1059`: `T: Convert[Int]`. A bound has a trait with one type parameter, which is
    /// `T`.
    fn refuse_type_args_of_bound(&mut self, bound: &str) -> Option<()> {
        let start = self.current_span().start;
        self.bump(); // [
        while !self.at_kind(|k| matches!(k, TokenKind::RBracket)) {
            self.parse_type()?;
            if !self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                break;
            }
            self.bump();
        }
        self.expect(
            |k| matches!(k, TokenKind::RBracket),
            "E1028",
            "expected ']' after type arguments",
        )?;
        let message = format!("the bound '{bound}' cannot have type arguments");
        let help = format!(
            "write `{bound}`, or `{bound}[Item = Int]` to say what its associated type 'Item' is; for a trait with more type parameters, declare a trait that has it as its supertrait: `trait Wanted[T]: {bound}[T, ..];`"
        );
        let span = Span::new(start, self.previous_span().end);
        self.diagnostics
            .push(Diagnostic::error("E1059", message, self.file, span).with_help(help));
        Some(())
    }

    /// `E1059`: `T: Source[Item: Show]`.
    fn refuse_bound_in_bound(&mut self, bound: &str, name: &str, start: usize) {
        self.bump(); // :
        let bounds = self.parse_bounds("expected trait bound after ':'");
        let message = format!("the bound '{bound}' cannot have a bound for its type '{name}'");
        let help = format!(
            "write it after the head, with the name of the type parameter: `where T::{name}: {}`",
            bounds.names.join(" + ")
        );
        let span = Span::new(start, self.previous_span().end);
        self.diagnostics
            .push(Diagnostic::error("E1059", message, self.file, span).with_help(help));
    }

    /// `[Item = Int, State = Int]` after the bound `bound`.
    fn parse_equal_items(&mut self, bound: &str, bounds: &mut ParsedBounds) -> Option<()> {
        self.bump(); // [
        while !self.at_kind(|k| matches!(k, TokenKind::RBracket)) {
            let (name, span) =
                self.expect_ident("E1059", "expected the name of an associated type")?;
            if self.at_kind(|k| matches!(k, TokenKind::Colon)) {
                self.refuse_bound_in_bound(bound, &name, span.start);
                if !self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                    break;
                }
                self.bump();
                continue;
            }
            self.expect(
                |k| matches!(k, TokenKind::Eq),
                "E1059",
                "expected '=' after the name of an associated type",
            )?;
            let ty = self.parse_type()?;
            let span = Span::new(span.start, ty.span.end);
            bounds.items.push((bound.to_string(), name, ty, span));
            if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                self.bump();
            } else {
                break;
            }
        }
        self.expect(
            |k| matches!(k, TokenKind::RBracket),
            "E1028",
            "expected ']' after type arguments",
        )?;
        Some(())
    }

    fn parse_where_clause(&mut self, generics: &mut [GenericParam]) {
        if !self.at_kind(|k| matches!(k, TokenKind::KwWhere)) {
            return;
        }
        self.bump();

        loop {
            let Some((generic_name, generic_span)) =
                self.expect_ident("E1020", "expected generic parameter in where clause")
            else {
                break;
            };
            let subject = named_type(&generic_name, generic_span);
            let Some(subject) = self.parse_associated_path(subject) else {
                break;
            };
            if let Some((_, name)) = associated_type(&subject) {
                if self.at_kind(|k| matches!(k, TokenKind::Eq)) {
                    let help = format!(
                        "say it in the bound with the trait: `{generic_name}: Trait[{name} = Int]`"
                    );
                    self.bump();
                    if self.parse_type().is_none() {
                        break;
                    }
                    let span = Span::new(subject.span.start, self.previous_span().end);
                    let message = "a `where` clause cannot say what an associated type is";
                    self.diagnostics
                        .push(Diagnostic::error("E1059", message, self.file, span).with_help(help));
                    if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                        self.bump();
                        continue;
                    }
                    break;
                }
            }
            if self
                .expect(
                    |k| matches!(k, TokenKind::Colon),
                    "E1023",
                    "expected ':' after generic parameter in where clause",
                )
                .is_none()
            {
                break;
            }

            let mut parsed = self.parse_bounds("expected trait bound in where clause");
            if let Some(param) = generics.iter_mut().find(|g| g.name == generic_name) {
                let mut names = std::mem::take(&mut parsed.names);
                let is_param = associated_type(&subject).is_none();
                let mut items = parsed.items_of(subject);
                if is_param {
                    names.retain(|bound| !param.bounds.contains(bound));
                    param.bounds.extend(names);
                } else {
                    items.bounds = names;
                }
                if !items.bounds.is_empty() || !items.equal.is_empty() {
                    param.items.push(items);
                }
            } else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1259",
                        format!(
                            "where clause references unknown generic parameter '{}'",
                            generic_name
                        ),
                        self.file,
                        generic_span,
                    )
                    .with_help("declare the generic parameter in the function signature"),
                );
            }

            if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                self.bump();
                continue;
            }
            break;
        }
    }

    fn parse_trait_method_signature(
        &mut self,
        attrs: Vec<Attribute>,
        is_async: bool,
        is_unsafe: bool,
        start: usize,
        visibility: Visibility,
    ) -> Option<Function> {
        self.bump(); // fn
        let (name, _) = self.expect_ident("E1004", "expected method name")?;
        let (mut generics, effect_variables) = self.parse_function_generics();
        self.expect(
            |k| matches!(k, TokenKind::LParen),
            "E1005",
            "expected '(' after method name",
        )?;
        let params = self.parse_params(true)?;
        self.expect_return_arrow("expected '->' with method return type")?;
        let ret_type = self.parse_return_type()?;
        self.parse_where_clause(&mut generics);
        let effects = self.parse_effects_clause()?;
        let capabilities = self.parse_capabilities_clause()?;
        let contract = self.parse_contract_clauses(Some((
            "a method of a trait has no `decreases` clause",
            "write the clause at the methods of the `impl` blocks",
        )))?;
        let is_default = self.at_kind(|k| matches!(k, TokenKind::LBrace));
        let body = if is_default {
            self.parse_block()?
        } else {
            let semi = self.expect(
                |k| matches!(k, TokenKind::Semi),
                "E1089",
                "expected ';' or a default body after trait method signature",
            )?;
            Block {
                stmts: Vec::new(),
                tail: None,
                span: Span::new(semi.start, semi.end),
            }
        };
        let span = Span::new(start, body.span.end);
        Some(Function {
            name,
            visibility,
            attrs,
            is_async,
            is_unsafe,
            is_extern: false,
            extern_abi: None,
            is_intrinsic: false,
            intrinsic_abi: None,
            is_total: false,
            is_default,
            is_const: false,
            generics,
            effect_variables,
            params,
            ret_type,
            effects,
            capabilities,
            requires: contract.requires,
            ensures: contract.ensures,
            requires_clause_count: contract.requires_count,
            ensures_clause_count: contract.ensures_count,
            body,
            span,
        })
    }

    fn parse_params(&mut self, allow_self_receiver: bool) -> Option<Vec<Param>> {
        let mut params = Vec::new();
        while !self.at_kind(|k| matches!(k, TokenKind::RParen)) {
            let attrs = self.parse_attributes();
            self.validate_attributes(&attrs, AttributeTarget::Param);
            if allow_self_receiver && params.is_empty() {
                if self.at_kind(|k| matches!(k, TokenKind::Ampersand)) {
                    let recv_start = self.current_span().start;
                    self.bump();
                    let mutable_receiver = self.at_kind(|k| matches!(k, TokenKind::KwMut));
                    if mutable_receiver {
                        self.bump();
                    }
                    let (recv_name, recv_span) =
                        self.expect_ident("E1083", "expected `self` after receiver reference")?;
                    if recv_name != "self" {
                        self.diagnostics.push(Diagnostic::error(
                            "E1083",
                            "expected `self` after receiver reference",
                            self.file,
                            recv_span,
                        ));
                        return None;
                    }
                    let span = Span::new(recv_start, recv_span.end);
                    params.push(Param {
                        name: "self".to_string(),
                        attrs,
                        ty: self.self_type_expr(span),
                        mutable_receiver,
                        span,
                    });
                    if self.param_separator(span.end) {
                        continue;
                    }
                    break;
                }
                if matches!(self.current().kind, TokenKind::Ident(ref name) if name == "self")
                    && !self
                        .peek(1)
                        .map(|token| matches!(token.kind, TokenKind::Colon))
                        .unwrap_or(false)
                {
                    let span = self.current_span();
                    self.bump();
                    params.push(Param {
                        name: "self".to_string(),
                        attrs,
                        ty: self.self_type_expr(span),
                        mutable_receiver: false,
                        span,
                    });
                    if self.param_separator(span.end) {
                        continue;
                    }
                    break;
                }
            }

            let start = self.current_span().start;
            let (name, name_span) = self.expect_ident("E1022", "expected parameter name")?;
            let is_repeated = params.iter().any(|p: &Param| p.name == name);
            self.refuse_repeated_name(is_repeated, "parameter", &name, name_span);
            let ty = match self.parameter_without_type(&name) {
                Some(ty) => ty,
                None => {
                    self.expect(
                        |k| matches!(k, TokenKind::Colon),
                        "E1023",
                        "expected ':' after parameter name",
                    )?;
                    self.parse_type()?
                }
            };
            let end = ty.span.end;
            params.push(Param {
                name,
                attrs,
                ty,
                mutable_receiver: false,
                span: Span::new(start, end),
            });
            if !self.param_separator(end) {
                break;
            }
        }
        self.expect(
            |k| matches!(k, TokenKind::RParen),
            "E1024",
            "expected ')' after parameters",
        )?;
        Some(params)
    }

    /// `E1111`: a parameter or type parameter has the name of an earlier one of the
    /// same list, so the earlier one could never be used.
    fn refuse_repeated_name(&mut self, is_repeated: bool, kind: &str, name: &str, span: Span) {
        if is_repeated {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1111",
                    format!("{kind} '{name}' is declared more than once"),
                    self.file,
                    span,
                )
                .with_help(format!("give each {kind} a name of its own")),
            );
        }
    }

    /// Consumes the `,` after the parameter or receiver that ends at
    /// `param_end` and returns whether the parameter list goes on. When the
    /// next parameter follows directly (`self x: Int`), the missing `,` is
    /// reported with a fix and parsing goes on as if it were there.
    fn param_separator(&mut self, param_end: usize) -> bool {
        if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
            self.bump();
            return true;
        }
        let param_follows = match &self.current().kind {
            TokenKind::Ident(_) => matches!(
                self.peek(1).map(|token| &token.kind),
                Some(TokenKind::Colon)
            ),
            // An attribute of the next parameter: `self #[note] x: T`.
            TokenKind::Hash => true,
            _ => false,
        };
        if !param_follows {
            return false;
        }
        let span = self.current_span();
        self.diagnostics.push(
            Diagnostic::error(
                "E1024",
                "expected ',' or ')' after parameter",
                self.file,
                span,
            )
            .with_help("separate parameters, and a method receiver from the first one, with ','")
            .with_fix(SuggestedFix {
                message: "insert ',' between the parameters".to_string(),
                replacement: Some(",".to_string()),
                start: Some(param_end),
                end: Some(param_end),
                confidence: Confidence::Certain,
            }),
        );
        true
    }

    fn self_type_expr(&self, span: Span) -> TypeExpr {
        TypeExpr {
            kind: TypeKind::Named {
                name: "Self".to_string(),
                args: Vec::new(),
            },
            span,
        }
    }

    /// Adds `.util.Id` to `name` when that is the path of a module in front of the
    /// name of a type or a trait. `end` is the end of the name, before and after.
    fn parse_module_path(&mut self, name: &mut String, mut end: usize) -> Option<usize> {
        while self.at_kind(|k| matches!(k, TokenKind::Dot)) {
            self.bump();
            let (segment, span) = self.expect_ident("E1027", "expected path segment")?;
            name.push('.');
            name.push_str(&segment);
            end = span.end;
        }
        Some(end)
    }

    /// Whether the dots after the name before the current token are the path of a
    /// module in front of `Type::name` or `Type { .. }`. Everything else with dots
    /// can also be the field of a value, and `type_names` decides what it is.
    fn at_module_path(&self, name: &str) -> bool {
        if !matches!(self.kind_after(0), Some(TokenKind::Dot)) {
            return false;
        }
        let mut offset = 0;
        let mut path = name.to_string();
        while let (Some(TokenKind::Dot), Some(TokenKind::Ident(segment))) =
            (self.kind_after(offset), self.kind_after(offset + 1))
        {
            path.push('.');
            path.push_str(segment);
            offset += 2;
        }
        offset > 0
            && match self.kind_after(offset) {
                Some(TokenKind::ColonColon) => {
                    matches!(self.kind_after(offset + 1), Some(TokenKind::Ident(_)))
                }
                _ => {
                    self.at_struct_literal_body(&path, offset)
                        || self.at_struct_literal_without_parentheses(&path, offset)
                }
            }
    }

    fn kind_after(&self, offset: usize) -> Option<&TokenKind> {
        self.peek(offset).map(|token| &token.kind)
    }

    fn parse_type(&mut self) -> Option<TypeExpr> {
        self.nested_type(|parser| {
            let ty = parser.parse_type_without_path()?;
            parser.parse_associated_path(ty)
        })
    }

    /// `::Item` after the type `owner`, as often as it is there.
    fn parse_associated_path(&mut self, mut owner: TypeExpr) -> Option<TypeExpr> {
        while self.at_kind(|k| matches!(k, TokenKind::ColonColon)) {
            self.bump();
            let (name, span) = self.expect_ident("E1027", "expected path segment")?;
            self.wrap_in_level();
            owner = TypeExpr {
                span: Span::new(owner.span.start, span.end),
                kind: TypeKind::Named {
                    name: format!("{ASSOCIATED_TYPE_PREFIX}{name}"),
                    args: vec![owner],
                },
            };
            if self.at_kind(|k| matches!(k, TokenKind::LBracket)) {
                self.report_type_form(
                    "an associated type cannot have type arguments",
                    "remove the '[..]'",
                    self.current_span(),
                );
                return None;
            }
        }
        Some(owner)
    }

    fn parse_type_without_path(&mut self) -> Option<TypeExpr> {
        let is_return_type = std::mem::take(&mut self.at_return_type);
        let start = self.current_span().start;
        if self.at_kind(|k| matches!(k, TokenKind::Underscore)) {
            let hole_span = self.current_span();
            self.bump();
            return Some(TypeExpr {
                kind: TypeKind::Hole,
                span: hole_span,
            });
        }
        if self.at_kind(|k| matches!(k, TokenKind::LParen)) {
            self.bump();
            if self.at_kind(|k| matches!(k, TokenKind::RParen)) {
                self.bump();
                let end = self.previous_span().end;
                return Some(TypeExpr {
                    kind: TypeKind::Unit,
                    span: Span::new(start, end),
                });
            }
            let first = self.parse_type()?;
            if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                self.bump();
                let mut items = vec![first];
                while !self.at_kind(|k| matches!(k, TokenKind::RParen)) {
                    let item = self.parse_type()?;
                    items.push(item);
                    if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                        self.bump();
                    } else {
                        break;
                    }
                }
                self.expect(
                    |k| matches!(k, TokenKind::RParen),
                    "E1025",
                    "expected ')' after tuple type",
                )?;
                let end = self.previous_span().end;
                return Some(TypeExpr {
                    kind: TypeKind::Named {
                        name: TUPLE_INTERNAL_NAME.to_string(),
                        args: items,
                    },
                    span: Span::new(start, end),
                });
            }
            self.expect(
                |k| matches!(k, TokenKind::RParen),
                "E1025",
                "expected ')' after parenthesized type",
            )?;
            let end = self.previous_span().end;
            return Some(TypeExpr {
                kind: first.kind,
                span: Span::new(start, end),
            });
        }

        if self.at_kind(|k| matches!(k, TokenKind::KwDyn)) {
            self.bump();
            let (name, first_span) =
                self.expect_ident("E1026", "expected trait name after 'dyn'")?;
            let mut full_name = name;
            let mut end = self.parse_module_path(&mut full_name, first_span.end)?;
            while self.at_kind(|k| matches!(k, TokenKind::ColonColon)) {
                self.bump();
                let (seg, seg_span) = self.expect_ident("E1027", "expected path segment")?;
                full_name.push_str("::");
                full_name.push_str(&seg);
                end = seg_span.end;
            }
            return Some(TypeExpr {
                kind: TypeKind::DynTrait {
                    trait_name: full_name,
                },
                span: Span::new(start, end),
            });
        }

        let (name, first_span) = self.expect_ident("E1026", "expected type name")?;
        let mut full_name = name;
        let mut end = self.parse_module_path(&mut full_name, first_span.end)?;
        if full_name != "Float" && !self.keeps_names {
            let canonical = canonical_primitive_type_name(&full_name);
            if canonical != full_name {
                full_name = canonical.to_owned();
            }
        }

        if full_name == "Fn" && self.at_kind(|k| matches!(k, TokenKind::LParen)) {
            self.bump();
            let mut args = Vec::new();
            while !self.at_kind(|k| matches!(k, TokenKind::RParen)) {
                let arg = self.parse_type()?;
                args.push(arg);
                if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect(
                |k| matches!(k, TokenKind::RParen),
                "E1069",
                "expected ')' after Fn parameter types",
            )?;
            self.expect(
                |k| matches!(k, TokenKind::Arrow),
                "E1070",
                "expected '->' after Fn parameter list",
            )?;
            let mut ret = self.parse_return_type()?;
            if !is_return_type {
                ret = self.parse_effects_of_fn_type(ret)?;
            }
            end = ret.span.end;
            args.push(ret);
            return Some(TypeExpr {
                kind: TypeKind::Named {
                    name: full_name,
                    args,
                },
                span: Span::new(start, end),
            });
        }

        let mut args = Vec::new();
        if self.at_kind(|k| matches!(k, TokenKind::Lt)) {
            // `Option<Int>`: generic arguments use square brackets. Parse
            // the angle form so one error covers the whole type.
            let open = self.current_span();
            self.bump();
            while !self
                .at_kind(|k| matches!(k, TokenKind::Gt | TokenKind::RShift | TokenKind::URShift))
                && self.pending_angle_closes.is_empty()
            {
                args.push(self.parse_type()?);
                if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                    self.bump();
                } else {
                    break;
                }
            }
            let Some(close) = self.expect_angle_close() else {
                self.diagnostics.push(Diagnostic::error(
                    "E1323",
                    "generic arguments use square brackets, not '<..>'",
                    self.file,
                    open,
                ));
                return None;
            };
            end = close + 1;
            self.diagnostics.push(
                Diagnostic::error(
                    "E1323",
                    format!("generic arguments use square brackets: write `{full_name}[..]`, not `{full_name}<..>`"),
                    self.file,
                    Span::new(open.start, end),
                )
                .with_help("Liyana writes type arguments as `Vec[Int]`, `Map[String, Int]`, `Option[T]`")
                .with_fix(SuggestedFix {
                    message: "replace '<' with '['".to_string(),
                    replacement: Some("[".to_string()),
                    start: Some(open.start),
                    end: Some(open.end), confidence: Confidence::Certain, })
                .with_fix(SuggestedFix {
                    message: "replace '>' with ']'".to_string(),
                    replacement: Some("]".to_string()),
                    start: Some(close),
                    end: Some(close + 1), confidence: Confidence::Certain, }),
            );
        } else if self.at_kind(|k| matches!(k, TokenKind::LBracket)) {
            self.bump();
            if self.at_kind(|k| matches!(k, TokenKind::RBracket)) {
                let message = "expected a type between '[' and ']'";
                let error = Diagnostic::error("E1026", message, self.file, self.current_span());
                self.diagnostics.push(error);
            }
            while !self.at_kind(|k| matches!(k, TokenKind::RBracket)) {
                let arg = self.parse_type()?;
                args.push(arg);
                if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                    self.bump();
                } else {
                    break;
                }
            }
            self.expect(
                |k| matches!(k, TokenKind::RBracket),
                "E1028",
                "expected ']' after type arguments",
            )?;
            end = self.previous_span().end;
        }

        Some(TypeExpr {
            kind: TypeKind::Named {
                name: full_name,
                args,
            },
            span: Span::new(start, end),
        })
    }

    fn parse_block(&mut self) -> Option<Block> {
        // Inside a block, `{` starts block expressions and struct literals
        // again, also when the block is part of a head.
        let braces = std::mem::replace(&mut self.braces, BraceContext::Operand);
        let block = self.nested_block(Self::parse_block_contents);
        self.braces = braces;
        block
    }

    fn parse_block_contents(&mut self) -> Option<Block> {
        let start = self
            .expect(
                |k| matches!(k, TokenKind::LBrace),
                "E1029",
                "expected '{' to start block",
            )?
            .start;

        let mut stmts = Vec::new();
        let mut tail = None;

        while !self.at_kind(|k| matches!(k, TokenKind::RBrace | TokenKind::Eof)) {
            if let Some(stmt) = self.recover_increment_stmt() {
                stmts.push(stmt);
                continue;
            }
            self.recover_var_keyword();
            if self.at_kind(|k| matches!(k, TokenKind::KwLet)) {
                match self.parse_let_stmt() {
                    Some(parsed) => stmts.extend(parsed),
                    None => self.recover_statement(),
                }
                continue;
            }
            if self.at_assignment_stmt_start() {
                match self.parse_assign_stmt() {
                    Some(stmt) => stmts.push(stmt),
                    None => self.recover_statement(),
                }
                continue;
            }
            if self.at_kind(|k| matches!(k, TokenKind::KwReturn)) {
                match self.parse_return_in_block() {
                    Some(ReturnInBlock::Stmt(stmt)) => stmts.push(stmt),
                    Some(ReturnInBlock::Tail(expr)) => {
                        tail = Some(Box::new(expr));
                        break;
                    }
                    None => self.recover_statement(),
                }
                continue;
            }

            self.block_statement = Some(self.current_span().start);
            match self.parse_expr() {
                Some(expr) => {
                    if self.at_kind(|k| matches!(k, TokenKind::Semi)) {
                        let span = expr.span.join(self.current_span());
                        self.bump();
                        stmts.push(Stmt::Expr { expr, span });
                    } else if is_block_like(&expr)
                        && !self.at_kind(|k| matches!(k, TokenKind::RBrace | TokenKind::Eof))
                    {
                        // `if`/`match`/`while`/`loop`/`for`/block expressions
                        // that end in `}` are statements without a `;`.
                        let span = expr.span;
                        stmts.push(Stmt::Expr { expr, span });
                    } else {
                        tail = Some(Box::new(expr));
                        break;
                    }
                }
                None => self.recover_statement(),
            }
        }

        let close = self.expect(
            |k| matches!(k, TokenKind::RBrace),
            "E1030",
            "expected '}' to close block",
        )?;

        Some(Block {
            stmts,
            tail,
            span: Span::new(start, close.end),
        })
    }

    fn parse_let_stmt(&mut self) -> Option<Vec<Stmt>> {
        let start = self.current_span().start;
        self.bump(); // let
        let mut_span = self.current_span();
        let mutable = if self.at_kind(|k| matches!(k, TokenKind::KwMut)) {
            self.bump();
            true
        } else {
            false
        };

        // `let (a, b) = ..`, `let P { x, y } = ..`, `let Some(x) = .. else ..`.
        let mut after_name = 1;
        while matches!(self.kind_after(after_name), Some(TokenKind::Dot)) {
            after_name += 2;
        }
        let starts_pattern = self.at_kind(|k| matches!(k, TokenKind::LParen))
            || (matches!(self.current().kind, TokenKind::Ident(_))
                && matches!(
                    self.kind_after(after_name),
                    Some(
                        TokenKind::LBrace
                            | TokenKind::LParen
                            | TokenKind::ColonColon
                            | TokenKind::At
                    )
                ));
        if starts_pattern {
            return self.parse_pattern_let(start, mutable);
        }
        let name = if self.at_kind(|k| matches!(k, TokenKind::Underscore)) {
            // `let _ = expr;` evaluates `expr` and binds no name.
            if mutable {
                self.report_mutable_discard(mut_span);
            }
            self.bump();
            DISCARD_BINDING.to_string()
        } else {
            self.expect_ident("E1031", "expected binding name after let")?
                .0
        };

        let ty = if self.at_kind(|k| matches!(k, TokenKind::Colon)) {
            self.bump();
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(
            |k| matches!(k, TokenKind::Eq),
            "E1032",
            "expected '=' in let binding",
        )?;
        let expr = self.parse_expr()?;
        let end = if self.at_kind(|k| matches!(k, TokenKind::Semi)) {
            let span = self.current_span();
            self.bump();
            span.end
        } else {
            // Point at the end of the binding, where the `;` belongs, not
            // at the next token (often on the next line).
            let span = Span::new(expr.span.end, expr.span.end);
            self.diagnostics.push(
                Diagnostic::error("E1033", "expected ';' after let binding", self.file, span)
                    .with_fix(self.semicolon_fix("insert ';' after let binding", expr.span.end)),
            );
            expr.span.end
        };

        let span = Span::new(start, end);
        Some(vec![Stmt::Let {
            mutable: mutable && name != DISCARD_BINDING,
            name,
            ty,
            pattern: None,
            expr,
            span,
        }])
    }

    /// `let mut _ = expr;`: there is no binding to change later. The
    /// statement keeps parsing as `let _ = expr;`.
    fn report_mutable_discard(&mut self, mut_span: Span) {
        let underscore = self.current_span();
        self.diagnostics.push(
            Diagnostic::error(
                "E1031",
                "`_` binds no name, so `let mut _` has nothing to make mutable",
                self.file,
                Span::new(mut_span.start, underscore.end),
            )
            .with_help("write `let _ = ...;`, or give the binding a name")
            .with_fix(SuggestedFix {
                message: "remove 'mut'".to_string(),
                replacement: Some(String::new()),
                start: Some(mut_span.start),
                end: Some(underscore.start),
                confidence: Confidence::Certain,
            }),
        );
    }

    /// `let PATTERN [: T] = expr [else { .. }];` for tuple, struct and
    /// refutable patterns, after `let [mut]`.
    fn parse_pattern_let(&mut self, start: usize, mutable: bool) -> Option<Vec<Stmt>> {
        let pattern = self.parse_pattern()?;
        let ty = if self.at_kind(|k| matches!(k, TokenKind::Colon)) {
            self.bump();
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(
            |k| matches!(k, TokenKind::Eq),
            "E1032",
            "expected '=' in let binding",
        )?;
        let expr = self.parse_expr()?;
        let else_block = if self.at_kind(|k| matches!(k, TokenKind::KwElse)) {
            self.bump();
            Some(self.parse_block()?)
        } else {
            None
        };
        let end = if self.at_kind(|k| matches!(k, TokenKind::Semi)) {
            let span = self.current_span();
            self.bump();
            span.end
        } else {
            let at = else_block
                .as_ref()
                .map(|block| block.span.end)
                .unwrap_or(expr.span.end);
            let span = Span::new(at, at);
            self.diagnostics.push(
                Diagnostic::error("E1033", "expected ';' after let binding", self.file, span)
                    .with_fix(self.semicolon_fix("insert ';' after let binding", at)),
            );
            at
        };
        let span = Span::new(start, end);

        if let Some(else_block) = else_block {
            if let Some(ty) = &ty {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1031",
                        "`let ... else` does not take a type annotation",
                        self.file,
                        ty.span,
                    )
                    .with_help(
                        "annotate the expression instead, for example with a typed helper binding",
                    ),
                );
                // The statement is consumed; keep parsing the block.
                return Some(Vec::new());
            }
            return Some(self.expand_let_match(pattern, mutable, expr, Some(else_block), span));
        }

        if let Some(refutable) = first_refutable_pattern(&pattern) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1110",
                    "refutable pattern in `let`: it does not match every value",
                    self.file,
                    refutable.span,
                )
                .with_help(
                    "use `let PATTERN = expr else { return ...; };` or `if let PATTERN = expr { ... }`",
                ),
            );
            // The statement is consumed; keep parsing the block.
            return Some(Vec::new());
        }
        // The pattern becomes one `let` for each name. The checker sees two equal
        // names of a `let .. else`.
        if let Some((name, at)) = first_repeated_binding(&pattern, &mut BTreeSet::new()) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E1252",
                    format!("duplicate binding '{name}' in pattern"),
                    self.file,
                    at,
                )
                .with_help("each variable name may be bound at most once per pattern"),
            );
        }
        if has_variant_or_tuple_struct(&pattern) {
            // `let mut whole @ PATTERN = expr;` can change `whole`.
            let has_whole = matches!(pattern.kind, PatternKind::Binding { .. });
            if mutable && !has_whole {
                self.report_mutable_pattern(span);
            }
            let value = whole_value(expr, ty);
            return Some(self.expand_let_match(pattern, mutable, value, None, span));
        }
        // `let whole @ PATTERN = expr;` binds `whole`, then destructures it.
        if let PatternKind::Binding {
            name,
            pattern: inner,
        } = pattern.kind
        {
            let whole = Expr::var(name.clone(), span);
            let mut stmts = vec![Stmt::Let {
                name,
                mutable,
                ty,
                pattern: None,
                expr,
                span,
            }];
            match inner.kind {
                PatternKind::Wildcard => {}
                PatternKind::Var(binding) => stmts.push(Stmt::Let {
                    name: binding,
                    mutable: false,
                    ty: None,
                    pattern: None,
                    expr: whole,
                    span,
                }),
                _ => {
                    let converted = self.convert_let_pattern(&inner)?;
                    let mut parts = self.expand_tuple_let(converted, None, whole, span);
                    keep_let_pattern(&mut parts, *inner);
                    stmts.extend(parts);
                }
            }
            return Some(stmts);
        }
        let converted = self.convert_let_pattern(&pattern)?;
        if mutable {
            self.report_mutable_pattern(span);
        }
        let mut stmts = self.expand_tuple_let(converted, ty, expr, span);
        keep_let_pattern(&mut stmts, pattern);
        Some(stmts)
    }

    fn report_mutable_pattern(&mut self, span: Span) {
        self.diagnostics.push(
            Diagnostic::error(
                "E1031",
                "destructuring `let` does not support `let mut`; mark individual bindings mutable later",
                self.file,
                span,
            )
            .with_help("remove `mut` here and use separate mutable bindings if needed"),
        );
    }

    /// `let P = e else { B };` desugars to a match whose catch-all arm
    /// (bound to `_$let_else`) runs `B`, which must diverge:
    /// - no bindings: `match e { P => (), _$let_else => B };`
    /// - one binding `x`: `let x = match e { P => x, _$let_else => B };`
    /// - more: `let tmp = match e { P => (x, y), .. }; let x = tmp.0; ..`
    ///
    /// `let Meters(x) = e;` has no catch-all arm, and its one arm has the place of the
    /// whole statement (`ast::is_let_match`). With `mut`, only the first name can change,
    /// which is `whole` in `let mut whole @ Meters(x) = e;`.
    fn expand_let_match(
        &mut self,
        pattern: Pattern,
        mutable: bool,
        expr: Expr,
        else_block: Option<Block>,
        span: Span,
    ) -> Vec<Stmt> {
        let mut names = Vec::new();
        collect_pattern_binding_names(&pattern, &mut names);
        let all_mutable = mutable && else_block.is_some();
        let value_span = pattern.span;
        let matched_value = match names.as_slice() {
            [] => Expr {
                kind: ExprKind::Unit,
                span: value_span,
            },
            [name] => Expr::var(name.clone(), value_span),
            _ => Expr {
                kind: ExprKind::StructInit {
                    name: TUPLE_INTERNAL_NAME.to_string(),
                    fields: names
                        .iter()
                        .enumerate()
                        .map(|(idx, name)| {
                            (
                                idx.to_string(),
                                Expr::var(name.clone(), value_span),
                                value_span,
                            )
                        })
                        .collect(),
                },
                span: value_span,
            },
        };
        let mut arms = vec![MatchArm {
            span: match else_block {
                Some(_) => pattern.span,
                None => span,
            },
            pattern,
            guard: None,
            body: matched_value,
        }];
        arms.extend(else_block.map(|block| {
            let span = block.span;
            let binding = PatternKind::Var(LET_ELSE_BINDING.to_string());
            MatchArm {
                pattern: Pattern {
                    kind: binding,
                    span,
                },
                guard: None,
                body: Expr {
                    kind: ExprKind::Block { block },
                    span,
                },
                span,
            }
        }));
        let matched = Expr {
            kind: ExprKind::Match {
                expr: Box::new(expr),
                arms,
            },
            span,
        };
        match names.len() {
            0 => vec![Stmt::Expr {
                expr: matched,
                span,
            }],
            1 => vec![Stmt::Let {
                name: names.remove(0),
                mutable,
                ty: None,
                pattern: None,
                expr: matched,
                span,
            }],
            _ => {
                let temp = format!("{LET_ELSE_TMP_PREFIX}{}", self.tuple_binding_counter);
                self.tuple_binding_counter += 1;
                let mut out = vec![Stmt::Let {
                    name: temp.clone(),
                    mutable: false,
                    ty: None,
                    pattern: None,
                    expr: matched,
                    span,
                }];
                for (idx, name) in names.into_iter().enumerate() {
                    out.push(Stmt::Let {
                        name,
                        mutable: all_mutable || (mutable && idx == 0),
                        ty: None,
                        pattern: None,
                        expr: Expr {
                            kind: ExprKind::FieldAccess {
                                base: Box::new(Expr::var(temp.clone(), span)),
                                field: idx.to_string(),
                            },
                            span,
                        },
                        span,
                    });
                }
                out
            }
        }
    }

    fn convert_let_pattern(&mut self, pattern: &Pattern) -> Option<TupleLetPattern> {
        match &pattern.kind {
            PatternKind::Var(name) => Some(TupleLetPattern::Binding {
                name: name.clone(),
                span: pattern.span,
            }),
            PatternKind::Wildcard => Some(TupleLetPattern::Wildcard),
            PatternKind::Variant { name, args } if name == TUPLE_INTERNAL_NAME => {
                let mut items = Vec::new();
                for arg in args {
                    items.push(self.convert_let_pattern(arg)?);
                }
                Some(TupleLetPattern::Tuple { items })
            }
            PatternKind::Struct { name, fields, .. } => {
                let mut converted: Vec<(String, TupleLetPattern)> = Vec::new();
                for field in fields {
                    if converted.iter().any(|(earlier, _)| *earlier == field.name) {
                        self.diagnostics.push(Diagnostic::error(
                            "E1245",
                            format!(
                                "duplicate field '{}' in struct pattern '{name}'",
                                field.name
                            ),
                            self.file,
                            field.pattern.span,
                        ));
                    }
                    converted.push((
                        field.name.clone(),
                        self.convert_let_pattern(&field.pattern)?,
                    ));
                }
                Some(TupleLetPattern::Struct {
                    name: name.clone(),
                    fields: converted,
                })
            }
            _ => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1031",
                        "tuple let destructuring supports only names, `_`, and nested tuples",
                        self.file,
                        pattern.span,
                    )
                    .with_help("rewrite the pattern as `(a, b, ...)` with bindings/wildcards only"),
                );
                None
            }
        }
    }

    fn expand_tuple_let(
        &mut self,
        pattern: TupleLetPattern,
        ty: Option<TypeExpr>,
        expr: Expr,
        span: Span,
    ) -> Vec<Stmt> {
        if matches!(pattern, TupleLetPattern::Struct { .. }) && ty.is_none() {
            // A struct pattern binds the value to its own temporary.
            let mut out = Vec::new();
            self.expand_tuple_let_pattern(pattern, expr, span, &mut out);
            return out;
        }
        let temp_name = self.next_tuple_let_name();
        let expr_span = expr.span;
        let mut out = vec![Stmt::Let {
            name: temp_name.clone(),
            mutable: false,
            ty,
            pattern: None,
            expr,
            span,
        }];
        let source = Expr::var(temp_name, expr_span);
        self.expand_tuple_let_pattern(pattern, source, span, &mut out);
        out
    }

    fn expand_tuple_let_pattern(
        &mut self,
        pattern: TupleLetPattern,
        source: Expr,
        span: Span,
        out: &mut Vec<Stmt>,
    ) {
        match pattern {
            TupleLetPattern::Binding {
                name,
                span: binding_span,
            } => {
                out.push(Stmt::Let {
                    name,
                    mutable: false,
                    ty: None,
                    pattern: None,
                    expr: source,
                    span: Span::new(binding_span.start, span.end),
                });
            }
            TupleLetPattern::Wildcard => {}
            TupleLetPattern::Tuple { items } => {
                for (idx, item) in items.into_iter().enumerate() {
                    let field_expr = Expr {
                        kind: ExprKind::FieldAccess {
                            base: Box::new(source.clone()),
                            field: idx.to_string(),
                        },
                        span: source.span,
                    };
                    self.expand_tuple_let_pattern(item, field_expr, span, out);
                }
            }
            TupleLetPattern::Struct { name, fields } => {
                // The value is bound to a temporary whose name records the
                // struct, so the checker can match it against the type.
                let id = self.tuple_binding_counter;
                self.tuple_binding_counter += 1;
                let temp = format!("{STRUCT_LET_TMP_PREFIX}{id}__{name}");
                out.push(Stmt::Let {
                    name: temp.clone(),
                    mutable: false,
                    ty: None,
                    pattern: None,
                    expr: source.clone(),
                    span,
                });
                let base = Expr::var(temp, source.span);
                for (field, item) in fields {
                    let field_expr = Expr {
                        kind: ExprKind::FieldAccess {
                            base: Box::new(base.clone()),
                            field,
                        },
                        span: source.span,
                    };
                    self.expand_tuple_let_pattern(item, field_expr, span, out);
                }
            }
        }
    }

    fn next_tuple_let_name(&mut self) -> String {
        let id = self.tuple_binding_counter;
        self.tuple_binding_counter += 1;
        format!("{TUPLE_LET_TMP_PREFIX}{id}")
    }

    fn parse_assign_stmt(&mut self) -> Option<Stmt> {
        let start = self.current_span().start;
        let (target, path) = self.parse_place()?;
        let Some(op) = assignment_operator(&self.current().kind) else {
            self.diagnostics.push(Diagnostic::error(
                "E1061",
                "expected assignment operator ('=', '+=', '-=', '*=', '/=', '%=', '&=', '|=', '^=', '<<=', '>>=', '>>>=')",
                self.file,
                self.current_span(),
            ));
            return None;
        };
        self.bump();
        let expr = self.parse_expr()?;
        let end = if self.at_kind(|k| matches!(k, TokenKind::Semi)) {
            let span = self.current_span();
            self.bump();
            span.end
        } else {
            let span = Span::new(expr.span.end, expr.span.end);
            self.diagnostics.push(
                Diagnostic::error("E1062", "expected ';' after assignment", self.file, span)
                    .with_fix(self.semicolon_fix("insert ';' after assignment", expr.span.end)),
            );
            expr.span.end
        };
        Some(Stmt::Assign {
            target,
            path,
            op,
            expr,
            span: Span::new(start, end),
        })
    }

    /// Parses the place an assignment writes: `name`, `*place` (what a box
    /// holds) or `(*place)`, and the projections that follow it.
    fn parse_place(&mut self) -> Option<(String, Vec<PlaceProjection>)> {
        let start = self.current_span();
        if self.at_kind(|k| matches!(k, TokenKind::Star)) {
            self.bump();
            let (target, mut path) = self.parse_place()?;
            path.push(PlaceProjection::Field {
                name: DEREF_FIELD.to_string(),
                span: Span::new(start.start, self.previous_span().end),
            });
            return Some((target, path));
        }
        let (target, mut path) = if self.at_kind(|k| matches!(k, TokenKind::LParen)) {
            self.bump();
            let inner = self.parse_place()?;
            self.expect(
                |k| matches!(k, TokenKind::RParen),
                "E1037",
                "expected ')' after expression",
            )?;
            inner
        } else {
            let (target, _) = self.expect_ident("E1060", "expected assignment target")?;
            (target, Vec::new())
        };
        path.extend(self.nested(Self::parse_place_path)?);
        Some((target, path))
    }

    /// Parses the projections after an assignment target: `.field`, `.0`
    /// (tuple element) and `[index]`.
    fn parse_place_path(&mut self) -> Option<Vec<PlaceProjection>> {
        let mut path = Vec::new();
        loop {
            self.wrap_in_level();
            if self.at_kind(|k| matches!(k, TokenKind::Dot)) {
                self.bump();
                let token = self.current().clone();
                match token.kind {
                    TokenKind::Ident(name) => {
                        self.bump();
                        path.push(PlaceProjection::Field {
                            name,
                            span: token.span,
                        });
                    }
                    TokenKind::Int(literal) if literal.suffix.is_none() => {
                        self.bump();
                        path.push(PlaceProjection::Field {
                            name: literal.value.to_string(),
                            span: token.span,
                        });
                    }
                    TokenKind::Float(literal) => {
                        // `t.0.1` lexes `0.1` as one float token.
                        let Some((first, second)) = split_nested_tuple_index(&literal) else {
                            self.diagnostics.push(Diagnostic::error(
                                "E1036",
                                "expected field name or tuple index after '.'",
                                self.file,
                                token.span,
                            ));
                            return None;
                        };
                        self.bump();
                        path.push(PlaceProjection::Field {
                            name: first,
                            span: token.span,
                        });
                        path.push(PlaceProjection::Field {
                            name: second,
                            span: token.span,
                        });
                    }
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "E1036",
                            "expected field name or tuple index after '.'",
                            self.file,
                            token.span,
                        ));
                        return None;
                    }
                }
                continue;
            }
            if self.at_kind(|k| matches!(k, TokenKind::LBracket)) {
                let open = self.current_span();
                self.bump();
                let index = self.parse_expr()?;
                let close = self.expect(
                    |k| matches!(k, TokenKind::RBracket),
                    "E1036",
                    "expected ']' after index",
                )?;
                path.push(PlaceProjection::Index {
                    index,
                    span: Span::new(open.start, close.end),
                });
                continue;
            }
            return Some(path);
        }
    }

    /// The fix for a missing `;` at `at`. It is certain when the statement is the last
    /// text of its line. What follows on the line can be a part of the statement.
    fn semicolon_fix(&self, message: &str, at: usize) -> SuggestedFix {
        let rest = self.source.get(at..).unwrap_or_default();
        let line = rest.lines().next().unwrap_or_default().trim_start();
        let is_end = line.is_empty() || line.starts_with(['}', '/']);
        let is_statement = |kind: &TokenKind| {
            matches!(
                kind,
                TokenKind::KwLet | TokenKind::KwReturn | TokenKind::KwWhile | TokenKind::KwFor
            )
        };
        SuggestedFix {
            message: message.to_string(),
            replacement: Some(";".to_string()),
            start: Some(at),
            end: Some(at),
            confidence: Confidence::certain_if(is_end || self.at_kind(is_statement)),
        }
    }

    /// Parses `return [expr]` at statement position. With a trailing `;` it
    /// is a return statement. Directly before the block's closing `}` it is the
    /// block's tail expression (`if x > 0 { x } else { return 0 }`).
    fn parse_return_in_block(&mut self) -> Option<ReturnInBlock> {
        let start = self.current_span().start;
        let ret = self.parse_return_expr()?;
        let ExprKind::Return { expr } = ret.kind else {
            unreachable!("parse_return_expr builds a return expression");
        };
        if self.at_kind(|k| matches!(k, TokenKind::Semi)) {
            let end = self.current_span().end;
            self.bump();
            return Some(ReturnInBlock::Stmt(Stmt::Return {
                expr: expr.map(|expr| *expr),
                span: Span::new(start, end),
            }));
        }
        if self.at_kind(|k| matches!(k, TokenKind::RBrace)) {
            return Some(ReturnInBlock::Tail(Expr {
                kind: ExprKind::Return { expr },
                span: ret.span,
            }));
        }
        let span = self.current_span();
        let insert_at = expr.as_ref().map(|e| e.span.end).unwrap_or(ret.span.end);
        self.diagnostics.push(
            Diagnostic::error("E1034", "expected ';' after return", self.file, span)
                .with_fix(self.semicolon_fix("insert ';' after return", insert_at)),
        );
        Some(ReturnInBlock::Stmt(Stmt::Return {
            expr: expr.map(|expr| *expr),
            span: Span::new(start, insert_at),
        }))
    }

    fn parse_expr(&mut self) -> Option<Expr> {
        self.nested(Self::parse_range)
    }

    /// Range expressions bind loosest: `a..b`, `a..=b`, `a..`, `..b`,
    /// `..=b`, `..`. Each is a builtin call (`ast::RANGE_BUILTIN` etc.).
    fn parse_range(&mut self) -> Option<Expr> {
        let start = self.current_span().start;
        let lower = if self.at_kind(|k| matches!(k, TokenKind::DotDot | TokenKind::DotDotEq)) {
            None
        } else {
            let lhs = self.parse_or()?;
            if !self.at_kind(|k| matches!(k, TokenKind::DotDot | TokenKind::DotDotEq))
                || self.at_next_arm()
            {
                return Some(lhs);
            }
            Some(lhs)
        };
        let inclusive = self.at_kind(|k| matches!(k, TokenKind::DotDotEq));
        let op_end = self.current_span().end;
        self.bump(); // .. or ..=
        let upper = if self.range_end_follows() {
            Some(self.nested(Self::parse_or)?)
        } else {
            None
        };
        let (callee, args) = match (lower, upper, inclusive) {
            (Some(lo), Some(hi), false) => (RANGE_BUILTIN, vec![lo, hi]),
            (Some(lo), Some(hi), true) => (RANGE_INCLUSIVE_BUILTIN, vec![lo, hi]),
            (Some(lo), None, false) => (RANGE_FROM_BUILTIN, vec![lo]),
            (None, Some(hi), false) => (RANGE_TO_BUILTIN, vec![hi]),
            (None, Some(hi), true) => (RANGE_TO_INCLUSIVE_BUILTIN, vec![hi]),
            (None, None, false) => (RANGE_FULL_BUILTIN, Vec::new()),
            (_, None, true) => {
                self.diagnostics.push(Diagnostic::error(
                    "E1310",
                    "`..=` needs an end value",
                    self.file,
                    Span::new(start, op_end),
                ));
                return None;
            }
        };
        let end = args.last().map_or(op_end, |arg| arg.span.end);
        let span = Span::new(start, end);
        Some(Expr {
            kind: ExprKind::Call {
                is_path: false,
                callee: Box::new(Expr::var(callee.to_string(), Span::new(start, op_end))),
                args,
                arg_names: Vec::new(),
                type_args: Vec::new(),
            },
            span,
        })
    }

    /// Whether an end value follows `..` (not a closing bracket, separator
    /// or the block of a `for`/`if`/`while` header).
    fn range_end_follows(&self) -> bool {
        !self.at_kind(|k| {
            matches!(
                k,
                TokenKind::RBracket
                    | TokenKind::RParen
                    | TokenKind::RBrace
                    | TokenKind::Comma
                    | TokenKind::Semi
                    | TokenKind::FatArrow
                    | TokenKind::Eof
            )
        }) && !(self.braces != BraceContext::Operand
            && self.at_kind(|k| matches!(k, TokenKind::LBrace)))
    }

    /// `first op next op next ..`, from the left. `op` gives the operator of a token.
    fn parse_chain(
        &mut self,
        first: Expr,
        op: fn(&TokenKind) -> Option<BinOp>,
        next: fn(&mut Self) -> Option<Expr>,
    ) -> Option<Expr> {
        let mut expr = first;
        while let Some(op) = op(&self.current().kind) {
            if self.at_next_arm() {
                break;
            }
            self.bump();
            let rhs = self.nested(next)?;
            self.wrap_in_level();
            let span = expr.span.join(rhs.span);
            let (lhs, rhs) = (Box::new(expr), Box::new(rhs));
            expr = Expr {
                kind: ExprKind::Binary { op, lhs, rhs },
                span,
            };
        }
        Some(expr)
    }

    fn parse_or(&mut self) -> Option<Expr> {
        let first = self.parse_and()?;
        let op = |it: &TokenKind| matches!(it, TokenKind::OrOr).then_some(BinOp::Or);
        self.parse_chain(first, op, Self::parse_and)
    }

    fn parse_and(&mut self) -> Option<Expr> {
        let first = self.parse_bit_or()?;
        let op = |it: &TokenKind| matches!(it, TokenKind::AndAnd).then_some(BinOp::And);
        self.parse_chain(first, op, Self::parse_bit_or)
    }

    fn parse_bit_or(&mut self) -> Option<Expr> {
        let first = self.parse_bit_xor()?;
        let op = |it: &TokenKind| matches!(it, TokenKind::Pipe).then_some(BinOp::BitOr);
        self.parse_chain(first, op, Self::parse_bit_xor)
    }

    fn parse_bit_xor(&mut self) -> Option<Expr> {
        let first = self.parse_bit_and()?;
        let op = |it: &TokenKind| matches!(it, TokenKind::Caret).then_some(BinOp::BitXor);
        self.parse_chain(first, op, Self::parse_bit_and)
    }

    fn parse_bit_and(&mut self) -> Option<Expr> {
        let first = self.parse_equality()?;
        let op = |it: &TokenKind| matches!(it, TokenKind::Ampersand).then_some(BinOp::BitAnd);
        self.parse_chain(first, op, Self::parse_equality)
    }

    fn parse_equality(&mut self) -> Option<Expr> {
        let first = self.parse_comparison()?;
        let op = |it: &TokenKind| match it {
            TokenKind::EqEq => Some(BinOp::Eq),
            TokenKind::Ne => Some(BinOp::Ne),
            _ => None,
        };
        self.parse_chain(first, op, Self::parse_comparison)
    }

    fn parse_comparison(&mut self) -> Option<Expr> {
        let first = self.parse_shift()?;
        let op = |it: &TokenKind| match it {
            TokenKind::Lt => Some(BinOp::Lt),
            TokenKind::Le => Some(BinOp::Le),
            TokenKind::Gt => Some(BinOp::Gt),
            TokenKind::Ge => Some(BinOp::Ge),
            _ => None,
        };
        self.parse_chain(first, op, Self::parse_shift)
    }

    fn parse_shift(&mut self) -> Option<Expr> {
        let first = self.parse_term()?;
        let op = |it: &TokenKind| match it {
            TokenKind::LShift => Some(BinOp::Shl),
            TokenKind::RShift => Some(BinOp::Shr),
            TokenKind::URShift => Some(BinOp::Ushr),
            _ => None,
        };
        self.parse_chain(first, op, Self::parse_term)
    }

    fn parse_term(&mut self) -> Option<Expr> {
        let first = self.parse_factor()?;
        let op = |it: &TokenKind| match it {
            TokenKind::Plus => Some(BinOp::Add),
            TokenKind::Minus => Some(BinOp::Sub),
            _ => None,
        };
        self.parse_chain(first, op, Self::parse_factor)
    }

    fn parse_factor(&mut self) -> Option<Expr> {
        let first = self.block_statement;
        let expr = self.parse_cast()?;
        if first == Some(expr.span.start) && self.starts_deref_after_block(&expr) {
            return Some(expr);
        }
        let op = |it: &TokenKind| match it {
            TokenKind::Star => Some(BinOp::Mul),
            TokenKind::Slash => Some(BinOp::Div),
            TokenKind::Percent => Some(BinOp::Mod),
            _ => None,
        };
        self.parse_chain(expr, op, Self::parse_cast)
    }

    /// `operand as Type`: binds tighter than binary operators and looser
    /// than unary ones (`-x as Int64` is `(-x) as Int64`). `as` is a
    /// contextual keyword, so it stays usable as an identifier elsewhere.
    /// The cast is the builtin call `$as:Type(operand)`.
    fn parse_cast(&mut self) -> Option<Expr> {
        let mut expr = self.parse_unary()?;
        while matches!(&self.current().kind, TokenKind::Ident(name) if name == "as") {
            self.bump();
            let ty = self.parse_type()?;
            self.wrap_in_level();
            let span = Span::new(expr.span.start, ty.span.end);
            let callee = format!("{}{}", CAST_BUILTIN_PREFIX, type_repr_text(&ty));
            expr = Expr {
                kind: ExprKind::Call {
                    is_path: false,
                    callee: Box::new(Expr::var(callee, ty.span)),
                    args: vec![expr],
                    arg_names: Vec::new(),
                    type_args: Vec::new(),
                },
                span,
            };
        }
        Some(expr)
    }

    /// Whether the `*` after a block expression at the start of a statement
    /// belongs to the next statement: it is on another line, or a value is
    /// assigned to what it names.
    fn starts_deref_after_block(&self, block: &Expr) -> bool {
        is_block_like(block)
            && self.at_kind(|k| matches!(k, TokenKind::Star))
            && (self
                .source
                .get(block.span.end..self.current_span().start)
                .is_some_and(|between| between.contains('\n'))
                || self.at_assignment_stmt_start())
    }

    fn parse_unary(&mut self) -> Option<Expr> {
        if self.at_kind(|k| matches!(k, TokenKind::Star)) {
            // `*b` is the value the box `b` holds.
            let start = self.current_span().start;
            self.bump();
            let expr = self.nested(Self::parse_unary)?;
            return Some(Expr {
                span: Span::new(start, expr.span.end),
                kind: ExprKind::FieldAccess {
                    base: Box::new(expr),
                    field: DEREF_FIELD.to_string(),
                },
            });
        }
        if self.at_kind(|k| matches!(k, TokenKind::Pipe | TokenKind::OrOr)) {
            return self.parse_closure_expr();
        }
        if self.at_kind(|k| matches!(k, TokenKind::Ampersand)) {
            let start = self.current_span().start;
            self.bump();
            let mutable = if self.at_kind(|k| matches!(k, TokenKind::KwMut)) {
                self.bump();
                true
            } else {
                false
            };
            let expr = self.nested(Self::parse_unary)?;
            return Some(Expr {
                span: Span::new(start, expr.span.end),
                kind: ExprKind::Borrow {
                    mutable,
                    expr: Box::new(expr),
                },
            });
        }
        if self.at_kind(|k| matches!(k, TokenKind::KwAwait)) {
            let start = self.current_span().start;
            self.bump();
            let expr = self.nested(Self::parse_unary)?;
            return Some(Expr {
                span: Span::new(start, expr.span.end),
                kind: ExprKind::Await {
                    expr: Box::new(expr),
                },
            });
        }
        if self.at_kind(|k| matches!(k, TokenKind::Minus)) {
            let start = self.current_span().start;
            self.bump();
            let expr = self.nested(Self::parse_unary)?;
            return Some(Expr {
                span: Span::new(start, expr.span.end),
                kind: ExprKind::Unary {
                    op: UnaryOp::Neg,
                    expr: Box::new(expr),
                },
            });
        }
        if self.at_kind(|k| matches!(k, TokenKind::Bang)) {
            let start = self.current_span().start;
            self.bump();
            let expr = self.nested(Self::parse_unary)?;
            return Some(Expr {
                span: Span::new(start, expr.span.end),
                kind: ExprKind::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(expr),
                },
            });
        }
        if self.at_kind(|k| matches!(k, TokenKind::Tilde)) {
            let start = self.current_span().start;
            self.bump();
            let expr = self.nested(Self::parse_unary)?;
            return Some(Expr {
                span: Span::new(start, expr.span.end),
                kind: ExprKind::Unary {
                    op: UnaryOp::BitNot,
                    expr: Box::new(expr),
                },
            });
        }
        self.parse_postfix()
    }

    fn parse_closure_expr(&mut self) -> Option<Expr> {
        let start = self.current_span().start;
        let mut params = Vec::new();
        if self.at_kind(|k| matches!(k, TokenKind::OrOr)) {
            self.bump();
        } else {
            self.expect(
                |k| matches!(k, TokenKind::Pipe),
                "E1071",
                "expected '|' to start closure expression",
            )?;

            while !self.at_kind(|k| matches!(k, TokenKind::Pipe)) {
                let param_start = self.current_span().start;
                let (name, name_span) =
                    self.expect_ident("E1072", "expected closure parameter name")?;
                let is_repeated = params.iter().any(|p: &ClosureParam| p.name == name);
                self.refuse_repeated_name(is_repeated, "parameter", &name, name_span);
                let ty = if self.at_kind(|k| matches!(k, TokenKind::Colon)) {
                    self.bump();
                    Some(self.parse_type()?)
                } else {
                    None
                };
                let param_end = ty.as_ref().map(|t| t.span.end).unwrap_or(name_span.end);
                params.push(ClosureParam {
                    name,
                    ty,
                    span: Span::new(param_start, param_end),
                });
                if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                    self.bump();
                } else {
                    break;
                }
            }

            self.expect(
                |k| matches!(k, TokenKind::Pipe),
                "E1073",
                "expected '|' to end closure parameters",
            )?;
        }
        // `-> T { .. }` annotates the return type; otherwise the body is a
        // block or a single expression and the return type is inferred.
        let (ret_type, body) = if self.at_kind(|k| matches!(k, TokenKind::Arrow)) {
            self.bump();
            let ret_type = self.parse_return_type()?;
            self.refuse_clause_of_closure()?;
            if !self.at_kind(|k| matches!(k, TokenKind::LBrace)) {
                let span = self.current_span();
                self.diagnostics.push(Diagnostic::error(
                    "E1074",
                    "a closure with a return type needs a block body: `|x| -> T { .. }`",
                    self.file,
                    span,
                ));
                return None;
            }
            (Some(ret_type), self.parse_block()?)
        } else if self.at_kind(|k| matches!(k, TokenKind::LBrace)) {
            (None, self.parse_block()?)
        } else {
            let value = self.parse_nested_expr()?;
            let span = value.span;
            (
                None,
                Block {
                    stmts: Vec::new(),
                    tail: Some(Box::new(value)),
                    span,
                },
            )
        };
        let end = body.span.end;
        Some(Expr {
            kind: ExprKind::Closure {
                params,
                ret_type,
                body,
            },
            span: Span::new(start, end),
        })
    }

    fn parse_postfix(&mut self) -> Option<Expr> {
        let first = self.block_statement.take();
        let arm = self.arm_body.take();
        let mut expr = self.parse_primary()?;
        if arm == Some(expr.span.start) && is_block_like(&expr) && self.starts_an_arm() {
            self.next_arm = Some(self.index);
            return Some(expr);
        }
        // `(*b).x = 1;` after `if .. { .. }` is a statement of its own, not
        // the arguments of a call.
        if first == Some(expr.span.start)
            && is_block_like(&expr)
            && self.at_kind(|k| matches!(k, TokenKind::LParen))
            && self.at_assignment_stmt_start()
        {
            return Some(expr);
        }
        // `::[T, U]` before a call's arguments: explicit generic arguments.
        let mut type_args: Option<Vec<TypeExpr>> = None;
        loop {
            let goes_on = |k: &TokenKind| {
                matches!(
                    k,
                    TokenKind::LParen | TokenKind::Dot | TokenKind::LBracket | TokenKind::Question
                )
            };
            if self.at_kind(goes_on) {
                self.wrap_in_level();
            }
            if type_args.is_none()
                && self.at_kind(|k| matches!(k, TokenKind::ColonColon))
                && matches!(
                    self.peek(1).map(|token| &token.kind),
                    Some(TokenKind::LBracket)
                )
            {
                self.bump(); // ::
                self.bump(); // [
                let mut types = Vec::new();
                while !self.at_kind(|k| matches!(k, TokenKind::RBracket)) {
                    types.push(self.parse_type()?);
                    if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                        self.bump();
                    } else {
                        break;
                    }
                }
                let close = self.expect(
                    |k| matches!(k, TokenKind::RBracket),
                    "E1312",
                    "expected ']' after explicit type arguments",
                )?;
                let is_call = self.at_kind(|k| matches!(k, TokenKind::LParen));
                // `Stack::SIZE::[Int]`
                let names_member = matches!(&expr.kind, ExprKind::Var(name) if name.contains("::"));
                if !types.is_empty() && !is_call && names_member {
                    let span = Span::new(expr.span.start, close.end);
                    expr = Expr {
                        kind: ExprKind::Call {
                            callee: Box::new(expr),
                            args: Vec::new(),
                            arg_names: Vec::new(),
                            type_args: types,
                            is_path: true,
                        },
                        span,
                    };
                    continue;
                }
                if types.is_empty() || !is_call {
                    self.diagnostics.push(Diagnostic::error(
                        "E1312",
                        if types.is_empty() {
                            "explicit type arguments `::[..]` need at least one type"
                        } else {
                            "explicit type arguments `::[..]` must be followed by call arguments"
                        },
                        self.file,
                        Span::new(expr.span.end, close.end),
                    ));
                    return None;
                }
                type_args = Some(types);
                continue;
            }
            if self.at_kind(|k| matches!(k, TokenKind::LParen)) {
                self.bump();
                let mut args = Vec::new();
                let mut arg_names: Vec<Option<String>> = Vec::new();
                let mut saw_named = false;
                while !self.at_kind(|k| matches!(k, TokenKind::RParen)) {
                    let mut parsed_named = false;
                    if let TokenKind::Ident(name) = &self.current().kind {
                        if self
                            .peek(1)
                            .map(|tok| matches!(tok.kind, TokenKind::Colon))
                            .unwrap_or(false)
                        {
                            let name = name.clone();
                            self.bump();
                            self.bump();
                            let value = self.parse_nested_expr()?;
                            if arg_names.is_empty() && !args.is_empty() {
                                arg_names.resize(args.len(), None);
                            }
                            args.push(value);
                            arg_names.push(Some(name));
                            saw_named = true;
                            parsed_named = true;
                        }
                    }

                    if !parsed_named {
                        let arg = self.parse_nested_expr()?;
                        if saw_named {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E1092",
                                    "positional arguments cannot follow named arguments",
                                    self.file,
                                    arg.span,
                                )
                                .with_help(
                                    "place positional arguments first, then named arguments",
                                ),
                            );
                        }
                        args.push(arg);
                        if !arg_names.is_empty() {
                            arg_names.push(None);
                        }
                    }

                    if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                        self.bump();
                    } else {
                        break;
                    }
                }
                let close = self.expect(
                    |k| matches!(k, TokenKind::RParen),
                    "E1035",
                    "expected ')' after function arguments",
                )?;
                if arg_names.iter().all(|name| name.is_none()) {
                    arg_names.clear();
                }
                let span = Span::new(expr.span.start, close.end);
                expr = Expr {
                    kind: ExprKind::Call {
                        is_path: false,
                        callee: Box::new(expr),
                        args,
                        arg_names,
                        type_args: type_args.take().unwrap_or_default(),
                    },
                    span,
                };
                expr = self.call_or_old_value(expr);
                continue;
            }

            if self.at_kind(|k| matches!(k, TokenKind::Dot)) {
                self.bump();
                let (field, field_span) = match self.current().kind.clone() {
                    TokenKind::Ident(name) => {
                        let span = self.current_span();
                        self.bump();
                        (name, span)
                    }
                    TokenKind::Int(literal) if literal.suffix.is_none() => {
                        let span = self.current_span();
                        self.bump();
                        (literal.value.to_string(), span)
                    }
                    TokenKind::Float(literal) => {
                        // `t.0.1` lexes `0.1` as one float token.
                        let span = self.current_span();
                        let Some((first, second)) = split_nested_tuple_index(&literal) else {
                            self.diagnostics.push(Diagnostic::error(
                                "E1036",
                                "expected field name or tuple index after '.'",
                                self.file,
                                span,
                            ));
                            return None;
                        };
                        self.bump();
                        self.wrap_in_level();
                        let inner_span = Span::new(expr.span.start, span.end);
                        expr = Expr {
                            kind: ExprKind::FieldAccess {
                                base: Box::new(expr),
                                field: first,
                            },
                            span: inner_span,
                        };
                        (second, span)
                    }
                    _ => {
                        self.diagnostics.push(Diagnostic::error(
                            "E1036",
                            "expected field name or tuple index after '.'",
                            self.file,
                            self.current_span(),
                        ));
                        return None;
                    }
                };
                let span = Span::new(expr.span.start, field_span.end);
                expr = Expr {
                    kind: ExprKind::FieldAccess {
                        base: Box::new(expr),
                        field,
                    },
                    span,
                };
                continue;
            }

            if self.at_kind(|k| matches!(k, TokenKind::LBracket)) {
                // `base[index]` is the builtin `$index(base, index)`.
                self.bump();
                let index = self.parse_nested_expr()?;
                let close = self.expect(
                    |k| matches!(k, TokenKind::RBracket),
                    "E1035",
                    "expected ']' after index expression",
                )?;
                let span = Span::new(expr.span.start, close.end);
                expr = Expr {
                    kind: ExprKind::Call {
                        is_path: false,
                        callee: Box::new(Expr::var(INDEX_BUILTIN.to_string(), span)),
                        args: vec![expr, index],
                        arg_names: Vec::new(),
                        type_args: Vec::new(),
                    },
                    span,
                };
                continue;
            }

            if self.at_kind(|k| matches!(k, TokenKind::Question)) {
                let end = self.current_span().end;
                self.bump();
                expr = Expr {
                    span: Span::new(expr.span.start, end),
                    kind: ExprKind::Try {
                        expr: Box::new(expr),
                    },
                };
                continue;
            }

            break;
        }
        Some(expr)
    }

    // Only take text that parse_primary immediately consumes. Keep the span
    // and token kind for diagnostics and leave other grammar forms intact.
    fn primary_token(&mut self) -> Token {
        let index = self.current_index();
        let token = &mut self.tokens[index];
        let kind = match &mut token.kind {
            TokenKind::Ident(text) => TokenKind::Ident(std::mem::take(text)),
            TokenKind::String(text) => TokenKind::String(std::mem::take(text)),
            TokenKind::Template(text) => TokenKind::Template(std::mem::take(text)),
            TokenKind::Int(literal) => TokenKind::Int(IntLiteralToken {
                raw_text: std::mem::take(&mut literal.raw_text),
                ..*literal
            }),
            TokenKind::Float(literal) => TokenKind::Float(crate::lexer::FloatLiteralToken {
                raw_text: std::mem::take(&mut literal.raw_text),
                ..*literal
            }),
            kind => kind.clone(),
        };
        Token {
            kind,
            span: token.span,
        }
    }

    fn parse_primary(&mut self) -> Option<Expr> {
        if let Some(word) = self.at_quantifier() {
            return self.parse_quantifier(word);
        }
        let token = self.primary_token();
        match token.kind {
            TokenKind::Int(literal) => {
                self.bump();
                let meta = Self::typed_int_literal_metadata(
                    literal.suffix,
                    literal.raw_value_span,
                    literal.raw_text,
                );
                Some(Expr {
                    kind: ExprKind::Int(literal.value, meta),
                    span: token.span,
                })
            }
            TokenKind::Float(literal) => {
                self.bump();
                let float_value = literal.value;
                let meta = Self::typed_float_literal_metadata(
                    literal.suffix,
                    literal.raw_value_span,
                    literal.raw_text,
                );
                Some(Expr {
                    kind: ExprKind::Float(float_value, meta),
                    span: token.span,
                })
            }
            TokenKind::String(value) => {
                self.bump();
                Some(Expr {
                    kind: ExprKind::String(value),
                    span: token.span,
                })
            }
            TokenKind::Template(raw) => {
                self.bump();
                self.parse_template_literal(&raw, token.span)
            }
            TokenKind::Char(value) => {
                self.bump();
                Some(Expr {
                    kind: ExprKind::Char(value),
                    span: token.span,
                })
            }
            TokenKind::KwTrue => {
                self.bump();
                Some(Expr {
                    kind: ExprKind::Bool(true),
                    span: token.span,
                })
            }
            TokenKind::KwFalse => {
                self.bump();
                Some(Expr {
                    kind: ExprKind::Bool(false),
                    span: token.span,
                })
            }
            TokenKind::KwNull => {
                self.bump();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E1051",
                        "null is not a language value; use Option and None/Some instead",
                        self.file,
                        token.span,
                    )
                    .with_help("replace `null` with `None` or a concrete `Some(...)` value")
                    // The type at this place is not known here.
                    .with_fix(SuggestedFix {
                        message: "write `None`".to_string(),
                        replacement: Some("None".to_string()),
                        start: Some(token.span.start),
                        end: Some(token.span.end),
                        confidence: Confidence::Guess,
                    }),
                );
                Some(Expr {
                    kind: ExprKind::Unit,
                    span: token.span,
                })
            }
            TokenKind::LParen => {
                self.bump();
                if self.at_kind(|k| matches!(k, TokenKind::RParen)) {
                    let end = self.current_span().end;
                    self.bump();
                    return Some(Expr {
                        kind: ExprKind::Unit,
                        span: Span::new(token.span.start, end),
                    });
                }
                let first = self.parse_nested_expr()?;
                if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                    self.bump();
                    let mut items = vec![first];
                    while !self.at_kind(|k| matches!(k, TokenKind::RParen)) {
                        let item = self.parse_nested_expr()?;
                        items.push(item);
                        if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let close = self.expect(
                        |k| matches!(k, TokenKind::RParen),
                        "E1037",
                        "expected ')' after tuple expression",
                    )?;
                    let fields = items
                        .into_iter()
                        .enumerate()
                        .map(|(idx, item)| {
                            let span = item.span;
                            (idx.to_string(), item, span)
                        })
                        .collect::<Vec<_>>();
                    return Some(Expr {
                        kind: ExprKind::StructInit {
                            name: TUPLE_INTERNAL_NAME.to_string(),
                            fields,
                        },
                        span: Span::new(token.span.start, close.end),
                    });
                }
                let close = self.expect(
                    |k| matches!(k, TokenKind::RParen),
                    "E1037",
                    "expected ')' after expression",
                )?;
                Some(Expr {
                    kind: first.kind,
                    span: Span::new(token.span.start, close.end),
                })
            }
            TokenKind::KwIf => self.parse_if_expr(),
            TokenKind::Label(_) => self.parse_labeled_loop(),
            TokenKind::KwFor => self.parse_for_expr(),
            TokenKind::KwWhile => self.parse_while_expr(),
            TokenKind::KwLoop => self.parse_loop_expr(),
            TokenKind::KwBreak => self.parse_break_expr(),
            TokenKind::KwContinue => self.parse_continue_expr(),
            TokenKind::KwReturn => self.parse_return_expr(),
            TokenKind::KwMatch => self.parse_match_expr(),
            TokenKind::KwUnsafe => {
                self.bump();
                let block = self.parse_block()?;
                Some(Expr {
                    span: Span::new(token.span.start, block.span.end),
                    kind: ExprKind::UnsafeBlock { block },
                })
            }
            TokenKind::LBracket => {
                // `[a, b, c]` is the builtin `$vec_literal(a, b, c)`.
                self.bump();
                let mut items = Vec::new();
                while !self.at_kind(|k| matches!(k, TokenKind::RBracket)) {
                    items.push(self.parse_nested_expr()?);
                    if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                        self.bump();
                    } else {
                        break;
                    }
                }
                let close = self.expect(
                    |k| matches!(k, TokenKind::RBracket),
                    "E1037",
                    "expected ']' after list items",
                )?;
                let span = Span::new(token.span.start, close.end);
                Some(Expr {
                    kind: ExprKind::Call {
                        is_path: false,
                        callee: Box::new(Expr::var(VEC_LITERAL_BUILTIN.to_string(), span)),
                        args: items,
                        arg_names: Vec::new(),
                        type_args: Vec::new(),
                    },
                    span,
                })
            }
            TokenKind::LBrace if self.braces == BraceContext::Operand => {
                let block = self.parse_block()?;
                Some(Expr {
                    span: block.span,
                    kind: ExprKind::Block { block },
                })
            }
            TokenKind::Ident(name) => {
                self.bump();
                let mut full_name = name;
                let mut end = token.span.end;
                if self.at_module_path(&full_name) {
                    end = self.parse_module_path(&mut full_name, end)?;
                }
                // `f::[Int](x)` ends the path at `::[`.
                while self.at_kind(|k| matches!(k, TokenKind::ColonColon))
                    && !matches!(
                        self.peek(1).map(|token| &token.kind),
                        Some(TokenKind::LBracket)
                    )
                {
                    self.bump();
                    let (segment, seg_span) =
                        self.expect_ident("E1088", "expected path segment after '::'")?;
                    full_name.push_str("::");
                    full_name.push_str(&segment);
                    end = seg_span.end;
                }
                if self.at_kind(|k| matches!(k, TokenKind::Bang))
                    && matches!(
                        self.peek(1).map(|token| &token.kind),
                        Some(TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace)
                    )
                    && self.current_span().start == end
                {
                    if let Some(list) = self.parse_macro_call(&full_name, token.span.start)? {
                        return Some(list);
                    }
                }
                let without_parentheses = self.at_struct_literal_without_parentheses(&full_name, 0);
                if without_parentheses || self.at_struct_literal_body(&full_name, 0) {
                    self.bump();
                    let mut fields = Vec::new();
                    while !self.at_kind(|k| matches!(k, TokenKind::RBrace)) {
                        let (field_name, field_span) =
                            self.expect_ident("E1038", "expected struct field name")?;
                        self.expect(
                            |k| matches!(k, TokenKind::Colon),
                            "E1039",
                            "expected ':' after field name",
                        )?;
                        let value = self.parse_nested_expr()?;
                        let span = field_span.join(value.span);
                        fields.push((field_name, value, span));
                        if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let close = self.expect(
                        |k| matches!(k, TokenKind::RBrace),
                        "E1040",
                        "expected '}' after struct literal",
                    )?;
                    let span = Span::new(token.span.start, close.end);
                    if without_parentheses {
                        self.report_struct_literal_without_parentheses(&full_name, span);
                    }
                    return Some(Expr {
                        kind: ExprKind::StructInit {
                            name: full_name,
                            fields,
                        },
                        span,
                    });
                }
                Some(Expr {
                    kind: ExprKind::Var(full_name),
                    span: Span::new(token.span.start, end),
                })
            }
            _ => {
                self.diagnostics.push(
                    Diagnostic::error("E1041", "expected expression", self.file, token.span)
                        .with_fix(crate::diagnostics::SuggestedFix {
                            message: "insert an expression".to_string(),
                            replacement: Some("0".to_string()),
                            start: Some(token.span.start),
                            end: Some(token.span.start),
                            confidence: Confidence::Guess,
                        }),
                );
                None
            }
        }
    }

    fn parse_if_expr(&mut self) -> Option<Expr> {
        let start = self.current_span().start;
        self.bump(); // if
        if self.at_kind(|k| matches!(k, TokenKind::KwLet)) {
            return self.parse_if_let_expr(start);
        }
        let cond = self.parse_expr_before_block()?;
        let then_block = self.parse_block()?;
        if self.recover_elif_keyword() {
            // `elif` now reads as `if`: parse it as `else if`.
            let nested = self.nested(Self::parse_if_expr)?;
            let end = nested.span.end;
            return Some(Expr {
                kind: ExprKind::If {
                    cond: Box::new(cond),
                    then_block,
                    else_block: Block {
                        span: nested.span,
                        stmts: Vec::new(),
                        tail: Some(Box::new(nested)),
                    },
                },
                span: Span::new(start, end),
            });
        }
        if !self.at_kind(|k| matches!(k, TokenKind::KwElse)) {
            // `if cond { ... }` without `else`: the missing branch is an
            // empty block, so the `if` has type `()`.
            let end = then_block.span.end;
            return Some(Expr {
                kind: ExprKind::If {
                    cond: Box::new(cond),
                    then_block,
                    else_block: Block {
                        stmts: Vec::new(),
                        tail: None,
                        span: Span::new(end, end),
                    },
                },
                span: Span::new(start, end),
            });
        }
        self.bump(); // else

        let else_block = if self.at_kind(|k| matches!(k, TokenKind::KwIf)) {
            let nested = self.nested(Self::parse_if_expr)?;
            Block {
                span: nested.span,
                stmts: Vec::new(),
                tail: Some(Box::new(nested)),
            }
        } else {
            self.parse_block()?
        };

        let end = else_block.span.end;
        Some(Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_block,
                else_block,
            },
            span: Span::new(start, end),
        })
    }

    fn parse_for_expr(&mut self) -> Option<Expr> {
        let start = self.current_span().start;
        self.bump(); // for
        let open_paren = if self.at_kind(|k| matches!(k, TokenKind::LParen))
            && matches!(
                self.peek(1).map(|t| &t.kind),
                Some(TokenKind::Ident(_) | TokenKind::Underscore)
            )
            && matches!(self.peek(2).map(|t| &t.kind), Some(TokenKind::KwIn))
        {
            let span = self.current_span();
            self.bump();
            Some(span)
        } else {
            None
        };
        let binding = if self.at_kind(|k| matches!(k, TokenKind::Underscore)) {
            // `for _ in items` runs the body once per item and binds no name.
            self.bump();
            DISCARD_BINDING.to_string()
        } else {
            self.expect_ident("E1031", "expected loop binding name after `for`")?
                .0
        };
        self.expect(
            |k| matches!(k, TokenKind::KwIn),
            "E1041",
            "expected `in` after loop binding in `for` expression",
        )?;

        let iterable = self.parse_expr_without_struct_literals()?;
        if let Some(open) = open_paren {
            let close = self.expect(
                |k| matches!(k, TokenKind::RParen),
                "E1326",
                "expected ')' to close the parenthesized `for` header",
            )?;
            self.diagnostics.push(
                Diagnostic::error(
                    "E1326",
                    "a `for` header takes no parentheses: write `for x in items { .. }`",
                    self.file,
                    Span::new(open.start, close.end),
                )
                .with_help("remove the parentheses around `x in items`")
                .with_fix(SuggestedFix {
                    message: "remove '('".to_string(),
                    replacement: Some(String::new()),
                    start: Some(open.start),
                    end: Some(open.end),
                    confidence: Confidence::Certain,
                })
                .with_fix(SuggestedFix {
                    message: "remove ')'".to_string(),
                    replacement: Some(String::new()),
                    start: Some(close.start),
                    end: Some(close.end),
                    confidence: Confidence::Certain,
                }),
            );
        }
        self.refuse_loop_clauses("for")?;
        let body = self.nested_loop(Self::parse_block)?;
        // `for i in a..b` and `for i in a..=b` count directly; other
        // iterables (including `Range` values) use the iterator protocol.
        match split_range_call(iterable) {
            Ok((lo, hi, inclusive)) => {
                Some(self.desugar_for_range(binding, lo, hi, inclusive, body, start))
            }
            Err(iterable) => Some(self.desugar_for_iter(binding, iterable, body, start)),
        }
    }

    /// `if let P = e { .. } [else ..]` after `if`: desugars to
    /// `match e { P => { .. }, _$if_let_else => { .. } }`.
    fn parse_if_let_expr(&mut self, start: usize) -> Option<Expr> {
        self.bump(); // let
        let pattern = self.parse_pattern()?;
        self.expect(
            |k| matches!(k, TokenKind::Eq),
            "E1032",
            "expected '=' after the pattern in `if let`",
        )?;
        let scrutinee = self.parse_expr_without_struct_literals()?;
        let then_block = self.parse_block()?;
        let else_block = if self.at_kind(|k| matches!(k, TokenKind::KwElse)) {
            self.bump();
            if self.at_kind(|k| matches!(k, TokenKind::KwIf)) {
                let nested = self.nested(Self::parse_if_expr)?;
                Block {
                    span: nested.span,
                    stmts: Vec::new(),
                    tail: Some(Box::new(nested)),
                }
            } else {
                self.parse_block()?
            }
        } else {
            let end = then_block.span.end;
            Block {
                stmts: Vec::new(),
                tail: None,
                span: Span::new(end, end),
            }
        };
        let end = else_block.span.end;
        let then_span = then_block.span;
        let else_span = else_block.span;
        Some(Expr {
            kind: ExprKind::Match {
                expr: Box::new(scrutinee),
                arms: vec![
                    MatchArm {
                        span: Span::new(pattern.span.start, then_span.end),
                        pattern,
                        guard: None,
                        body: Expr {
                            kind: ExprKind::Block { block: then_block },
                            span: then_span,
                        },
                    },
                    MatchArm {
                        pattern: Pattern {
                            kind: PatternKind::Var(IF_LET_ELSE_BINDING.to_string()),
                            span: else_span,
                        },
                        guard: None,
                        body: Expr {
                            kind: ExprKind::Block { block: else_block },
                            span: else_span,
                        },
                        span: else_span,
                    },
                ],
            },
            span: Span::new(start, end),
        })
    }

    fn parse_while_expr(&mut self) -> Option<Expr> {
        let start = self.current_span().start;
        self.bump(); // while
        if self.at_kind(|k| matches!(k, TokenKind::KwLet)) {
            return self.parse_while_let_expr(start);
        }
        let cond = self.parse_expr_before_block()?;
        let clauses = self.parse_loop_clauses()?;
        let body = self.nested_loop(Self::parse_block)?;
        let end = body.span.end;
        let (cond, body) = clauses.add_to(cond, body, self);
        Some(Expr {
            kind: ExprKind::While {
                label: None,
                cond: Box::new(cond),
                body,
            },
            span: Span::new(start, end),
        })
    }

    /// `while let P = e { .. }` after `while`: desugars to
    /// `loop { match e { P => { .. }, _$while_let_end => break } }`.
    fn parse_while_let_expr(&mut self, start: usize) -> Option<Expr> {
        self.bump(); // let
        let pattern = self.parse_pattern()?;
        self.expect(
            |k| matches!(k, TokenKind::Eq),
            "E1032",
            "expected '=' after the pattern in `while let`",
        )?;
        let scrutinee = self.parse_expr_without_struct_literals()?;
        self.refuse_loop_clauses("while let")?;
        let body = self.nested_loop(Self::parse_block)?;
        let span = Span::new(start, body.span.end);
        let body_span = body.span;
        let end_marker = Span::new(body_span.end, body_span.end);
        let matched = Expr {
            kind: ExprKind::Match {
                expr: Box::new(scrutinee),
                arms: vec![
                    MatchArm {
                        span: Span::new(pattern.span.start, body_span.end),
                        pattern,
                        guard: None,
                        body: Expr {
                            kind: ExprKind::Block { block: body },
                            span: body_span,
                        },
                    },
                    MatchArm {
                        pattern: Pattern {
                            kind: PatternKind::Var(WHILE_LET_END_BINDING.to_string()),
                            span: end_marker,
                        },
                        guard: None,
                        body: Expr {
                            kind: ExprKind::Break {
                                expr: None,
                                label: None,
                            },
                            span: end_marker,
                        },
                        span: end_marker,
                    },
                ],
            },
            span,
        };
        Some(Expr {
            kind: ExprKind::Loop {
                label: None,
                body: Block {
                    stmts: Vec::new(),
                    tail: Some(Box::new(matched)),
                    span,
                },
            },
            span,
        })
    }

    fn parse_loop_expr(&mut self) -> Option<Expr> {
        let start = self.current_span().start;
        self.bump(); // loop
        self.refuse_loop_clauses("loop")?;
        let body = self.nested_loop(Self::parse_block)?;
        let end = body.span.end;
        Some(Expr {
            kind: ExprKind::Loop { body, label: None },
            span: Span::new(start, end),
        })
    }

    /// `'label: while ..`, `'label: loop ..` or `'label: for ..`.
    fn parse_labeled_loop(&mut self) -> Option<Expr> {
        let start = self.current_span().start;
        let label = self.parse_loop_label()?;
        self.expect(
            |k| matches!(k, TokenKind::Colon),
            "E1306",
            "expected ':' after a loop label",
        )?;
        let mut expr = match &self.current().kind {
            TokenKind::KwWhile => self.parse_while_expr()?,
            TokenKind::KwLoop => self.parse_loop_expr()?,
            TokenKind::KwFor => self.parse_for_expr()?,
            _ => {
                let span = self.current_span();
                self.diagnostics.push(Diagnostic::error(
                    "E1306",
                    format!("label '{label} must be followed by `while`, `loop` or `for`"),
                    self.file,
                    span,
                ));
                return None;
            }
        };
        let labeled = set_loop_label(&mut expr, label);
        debug_assert!(labeled, "every loop form contains a loop");
        expr.span = Span::new(start, expr.span.end);
        Some(expr)
    }

    /// Consumes a `'label` token and returns its name.
    fn parse_loop_label(&mut self) -> Option<String> {
        let TokenKind::Label(name) = &self.current().kind else {
            return None;
        };
        let name = name.clone();
        self.bump();
        Some(name)
    }

    fn parse_break_expr(&mut self) -> Option<Expr> {
        let start = self.current_span().start;
        self.bump(); // break
        let label = if matches!(self.current().kind, TokenKind::Label(_)) {
            self.parse_loop_label()
        } else {
            None
        };
        let expr = if self.break_has_value_start() {
            Some(Box::new(self.parse_expr()?))
        } else {
            None
        };
        let end = expr
            .as_ref()
            .map(|expr| expr.span.end)
            .unwrap_or_else(|| self.previous_span().end);
        Some(Expr {
            kind: ExprKind::Break { expr, label },
            span: Span::new(start, end),
        })
    }

    /// `return` used as an expression, for example `None => return 0,`.
    /// Statement-level `return expr;` is parsed by the statement parser.
    fn parse_return_expr(&mut self) -> Option<Expr> {
        let start = self.current_span().start;
        self.bump(); // return
        let expr = if self.break_has_value_start() {
            Some(Box::new(self.parse_expr()?))
        } else {
            None
        };
        let end = expr
            .as_ref()
            .map(|expr| expr.span.end)
            .unwrap_or_else(|| self.previous_span().end);
        Some(Expr {
            kind: ExprKind::Return { expr },
            span: Span::new(start, end),
        })
    }

    fn parse_continue_expr(&mut self) -> Option<Expr> {
        let start = self.current_span().start;
        self.bump(); // continue
        let label = if matches!(self.current().kind, TokenKind::Label(_)) {
            self.parse_loop_label()
        } else {
            None
        };
        Some(Expr {
            kind: ExprKind::Continue { label },
            span: Span::new(start, self.previous_span().end),
        })
    }

    fn parse_template_literal(&mut self, raw: &str, token_span: Span) -> Option<Expr> {
        let content_offset = token_span.start + template_text_start(token_span, raw);
        let mut template = String::new();
        let mut literal = String::new();
        let mut args = Vec::new();
        let mut cursor = 0usize;

        while cursor < raw.len() {
            let Some(ch) = raw[cursor..].chars().next() else {
                break;
            };
            match ch {
                '\\' => {
                    if let Some((escaped, consumed)) =
                        self.parse_template_escape(raw, cursor, token_span)
                    {
                        literal.push(escaped);
                        cursor += consumed;
                    } else {
                        return None;
                    }
                }
                '{' => {
                    if cursor + 1 < raw.len() && raw.as_bytes()[cursor + 1] == b'{' {
                        literal.push('{');
                        cursor += 2;
                        continue;
                    }

                    template.push_str(&crate::ast::escape_template_text(&literal));
                    literal.clear();

                    let expr_start = cursor + ch.len_utf8();
                    let closing = end_of_expression(raw, expr_start);
                    let Some(expr_end) = closing else {
                        self.diagnostics.push(Diagnostic::error(
                            "E1001",
                            "unterminated interpolation expression",
                            self.file,
                            Span::new(content_offset + cursor, token_span.end),
                        ));
                        return None;
                    };

                    let expr_src = raw[expr_start..expr_end].trim_start();
                    if expr_src.is_empty() {
                        self.diagnostics.push(Diagnostic::error(
                            "E1001",
                            "empty interpolation expression",
                            self.file,
                            Span::new(content_offset + expr_start, content_offset + expr_end),
                        ));
                        return None;
                    }

                    let expr_offset = content_offset + expr_end - expr_src.len();
                    let expr = self.parse_template_expr_fragment(expr_src, expr_offset)?;
                    template.push_str(&format!("{{{}}}", args.len()));
                    args.push(expr);

                    cursor = expr_end + 1;
                }
                '}' => {
                    if cursor + 1 < raw.len() && raw.as_bytes()[cursor + 1] == b'}' {
                        literal.push('}');
                        cursor += 2;
                        continue;
                    }

                    self.diagnostics.push(Diagnostic::error(
                        "E1001",
                        "unescaped '}' in template string; use '\\}' or '}}' for a literal brace",
                        self.file,
                        Span::new(content_offset + cursor, content_offset + cursor + 1),
                    ));
                    return None;
                }
                _ => {
                    literal.push(ch);
                    cursor += ch.len_utf8();
                }
            }
        }

        if args.is_empty() {
            return Some(Expr {
                kind: ExprKind::String(literal),
                span: token_span,
            });
        }
        template.push_str(&crate::ast::escape_template_text(&literal));
        Some(Expr {
            kind: ExprKind::TemplateLiteral { template, args },
            span: token_span,
        })
    }

    /// Parses the expression between two braces. `offset` is its place in the file.
    fn parse_template_expr_fragment(&mut self, expr_src: &str, offset: usize) -> Option<Expr> {
        let (mut tokens, mut lex_diags) = lex_template_expression(expr_src, self.file);
        for token in &mut tokens {
            token.move_by(offset);
        }

        let mut parser = Parser::new(self.file, tokens);
        parser.levels.open = self.levels.open;
        parser.for_counter = self.for_counter;
        parser.tuple_binding_counter = self.tuple_binding_counter;
        parser.in_ensures = self.in_ensures;

        let expr = parser.parse_expr();
        self.levels.height = self.levels.height.max(parser.levels.height);
        if let Some(too_deep) = parser.levels.too_deep {
            let diagnostics = self.diagnostics.len();
            self.levels.too_deep = Some(TooDeep {
                diagnostics,
                ..too_deep
            });
            return None;
        }
        if expr.is_some() && parser.at_kind(|k| matches!(k, TokenKind::Colon)) {
            let colon = parser.current_span().start - offset;
            // The text behind the colon is no code: `10f` in `:.10f` is no wrong number.
            lex_diags.retain(|diag| diag.spans.iter().any(|span| span.start < colon));
            let help = format_specifier_help(&expr_src[..colon], &expr_src[colon + 1..]);
            let span = Span::new(offset + colon, offset + expr_src.trim_end().len());
            let message = "an f-string has no format specifiers";
            let error = Diagnostic::error("E1001", message, self.file, span);
            parser.diagnostics.push(error.with_help(help));
        } else if expr.is_some() && !parser.at_kind(|k| matches!(k, TokenKind::Eof)) {
            let error = Diagnostic::error(
                "E1001",
                "expected end of interpolation expression",
                self.file,
                parser.current_span(),
            );
            // `f"{a", "b}"`: the text behind the braces looks like a string.
            let is_text = parser.at_kind(|k| matches!(k, TokenKind::String(_)));
            parser.diagnostics.push(match is_text {
                true => error.with_help("is a `}` missing before this quote?"),
                false => error,
            });
        }

        for diag in lex_diags {
            self.diagnostics.push(Self::shift_diagnostic(diag, offset));
        }
        self.diagnostics.extend(parser.diagnostics);
        self.for_counter = parser.for_counter;
        self.tuple_binding_counter = parser.tuple_binding_counter;
        expr
    }

    fn shift_diagnostic(mut diag: Diagnostic, offset: usize) -> Diagnostic {
        for span in &mut diag.spans {
            span.start = span.start.saturating_add(offset);
            span.end = span.end.saturating_add(offset);
        }
        for fix in &mut diag.suggested_fixes {
            if let Some(start) = fix.start.as_mut() {
                *start = start.saturating_add(offset);
            }
            if let Some(end) = fix.end.as_mut() {
                *end = end.saturating_add(offset);
            }
        }
        diag
    }

    fn parse_template_escape(
        &mut self,
        raw: &str,
        index: usize,
        token_span: Span,
    ) -> Option<(char, usize)> {
        let content_offset = token_span.start + template_text_start(token_span, raw);
        let mut chars = raw[index..].chars();
        let slash = chars.next()?;
        if slash != '\\' {
            return None;
        }
        let Some(next) = chars.next() else {
            self.diagnostics.push(Diagnostic::error(
                "E0006",
                "unterminated template string literal",
                self.file,
                Span::new(content_offset + index, token_span.end),
            ));
            return None;
        };

        let simple = match next {
            'n' => Some('\n'),
            'r' => Some('\r'),
            't' => Some('\t'),
            '0' => Some('\0'),
            '"' => Some('"'),
            '\'' => Some('\''),
            '\\' => Some('\\'),
            '{' => Some('{'),
            '}' => Some('}'),
            _ => None,
        };
        if let Some(value) = simple {
            return Some((value, 1 + next.len_utf8()));
        }

        if next != 'u' {
            self.diagnostics.push(Diagnostic::error(
                "E0005",
                format!("unsupported escape sequence '\\{next}'"),
                self.file,
                Span::new(
                    content_offset + index,
                    content_offset + index + 1 + next.len_utf8(),
                ),
            ));
            return None;
        }

        let mut cursor = index + 1 + next.len_utf8();
        if cursor >= raw.len() || raw.as_bytes()[cursor] != b'{' {
            self.diagnostics.push(Diagnostic::error(
                "E0005",
                "invalid Unicode escape, expected `\\u{...}`",
                self.file,
                Span::new(
                    content_offset + index,
                    content_offset + cursor.min(raw.len()),
                ),
            ));
            return None;
        }
        cursor += 1;
        let digits_start = cursor;
        while cursor < raw.len() {
            let c = raw[cursor..]
                .chars()
                .next()
                .expect("template unicode escape cursor");
            if c.is_ascii_hexdigit() {
                cursor += c.len_utf8();
            } else {
                break;
            }
        }
        let digits_end = cursor;
        if cursor >= raw.len() || raw.as_bytes()[cursor] != b'}' {
            self.diagnostics.push(Diagnostic::error(
                "E0005",
                "invalid Unicode escape, expected closing `}`",
                self.file,
                Span::new(
                    content_offset + index,
                    content_offset + cursor.min(raw.len()),
                ),
            ));
            return None;
        }

        if digits_start == digits_end {
            self.diagnostics.push(Diagnostic::error(
                "E0005",
                "invalid Unicode escape, missing codepoint digits",
                self.file,
                Span::new(content_offset + index, content_offset + cursor + 1),
            ));
            return None;
        }

        let digits = &raw[digits_start..digits_end];
        if digits.len() > 6 {
            self.diagnostics.push(Diagnostic::error(
                "E0005",
                "invalid Unicode escape, codepoint has too many hex digits",
                self.file,
                Span::new(content_offset + index, content_offset + cursor + 1),
            ));
            return None;
        }

        let Some(codepoint) = u32::from_str_radix(digits, 16).ok() else {
            self.diagnostics.push(Diagnostic::error(
                "E0005",
                "invalid Unicode escape codepoint",
                self.file,
                Span::new(content_offset + index, content_offset + cursor + 1),
            ));
            return None;
        };
        let Some(ch) = char::from_u32(codepoint) else {
            self.diagnostics.push(Diagnostic::error(
                "E0005",
                "invalid Unicode codepoint in escape sequence",
                self.file,
                Span::new(content_offset + index, content_offset + cursor + 1),
            ));
            return None;
        };

        Some((ch, cursor + 1 - index))
    }
    /// Parses an expression with the given meaning of `{`.
    fn parse_expr_in(&mut self, braces: BraceContext) -> Option<Expr> {
        let prev = std::mem::replace(&mut self.braces, braces);
        let expr = self.parse_expr();
        self.braces = prev;
        expr
    }

    /// Parses the expression of a `for`, `if let` or `while let` head.
    fn parse_expr_without_struct_literals(&mut self) -> Option<Expr> {
        self.parse_expr_in(BraceContext::BeforeBlockOnly)
    }

    /// Parses an expression inside brackets (parentheses, call arguments,
    /// struct literal fields, `match` arms): struct literals and block
    /// expressions are allowed again there.
    fn parse_nested_expr(&mut self) -> Option<Expr> {
        self.parse_expr_in(BraceContext::Operand)
    }

    /// Parses an `if` or `while` condition, a `match` scrutinee or a contract.
    fn parse_expr_before_block(&mut self) -> Option<Expr> {
        self.parse_expr_in(BraceContext::BeforeBlock)
    }

    fn next_for_id(&mut self) -> usize {
        let id = self.for_counter;
        self.for_counter += 1;
        id
    }

    fn make_for_name(&self, prefix: &str, id: usize) -> String {
        format!("aic_for_{prefix}_{id}")
    }

    fn make_bool_expr(&self, value: bool, span: Span) -> Expr {
        Expr {
            kind: ExprKind::Bool(value),
            span,
        }
    }

    fn int_literal_suffix_to_ast(
        suffix: IntLiteralSuffixToken,
    ) -> (IntLiteralSuffix, IntLiteralKind, &'static str) {
        match suffix {
            IntLiteralSuffixToken::I8 => (IntLiteralSuffix::I8, IntLiteralSuffix::I8.kind(), "i8"),
            IntLiteralSuffixToken::I16 => {
                (IntLiteralSuffix::I16, IntLiteralSuffix::I16.kind(), "i16")
            }
            IntLiteralSuffixToken::I32 => {
                (IntLiteralSuffix::I32, IntLiteralSuffix::I32.kind(), "i32")
            }
            IntLiteralSuffixToken::I64 => {
                (IntLiteralSuffix::I64, IntLiteralSuffix::I64.kind(), "i64")
            }
            IntLiteralSuffixToken::I128 => (
                IntLiteralSuffix::I64,
                IntLiteralKind {
                    signedness: IntLiteralSignedness::Signed,
                    width: IntLiteralWidth::W128,
                },
                "i128",
            ),
            IntLiteralSuffixToken::U8 => (IntLiteralSuffix::U8, IntLiteralSuffix::U8.kind(), "u8"),
            IntLiteralSuffixToken::U16 => {
                (IntLiteralSuffix::U16, IntLiteralSuffix::U16.kind(), "u16")
            }
            IntLiteralSuffixToken::U32 => {
                (IntLiteralSuffix::U32, IntLiteralSuffix::U32.kind(), "u32")
            }
            IntLiteralSuffixToken::U64 => {
                (IntLiteralSuffix::U64, IntLiteralSuffix::U64.kind(), "u64")
            }
            IntLiteralSuffixToken::U128 => (
                IntLiteralSuffix::U64,
                IntLiteralKind {
                    signedness: IntLiteralSignedness::Unsigned,
                    width: IntLiteralWidth::W128,
                },
                "u128",
            ),
        }
    }

    fn float_literal_suffix_to_ast(
        suffix: FloatLiteralSuffixToken,
    ) -> (FloatLiteralSuffix, FloatLiteralKind, &'static str) {
        match suffix {
            FloatLiteralSuffixToken::F32 => (
                FloatLiteralSuffix::F32,
                FloatLiteralSuffix::F32.kind(),
                "f32",
            ),
            FloatLiteralSuffixToken::F64 => (
                FloatLiteralSuffix::F64,
                FloatLiteralSuffix::F64.kind(),
                "f64",
            ),
        }
    }

    fn typed_int_literal_metadata(
        suffix: Option<IntLiteralSuffixToken>,
        raw_value_span: Span,
        raw_literal_text: String,
    ) -> Option<Box<IntLiteralMetadata>> {
        let suffix = suffix?;
        let (ast_suffix, ast_kind, suffix_text) = Self::int_literal_suffix_to_ast(suffix);
        let ast_meta = IntLiteralMetadata::with_kind_and_suffix_text(
            ast_suffix,
            ast_kind,
            suffix_text,
            raw_value_span,
            raw_literal_text,
        );
        Some(Box::new(ast_meta))
    }

    fn typed_float_literal_metadata(
        suffix: Option<FloatLiteralSuffixToken>,
        raw_value_span: Span,
        raw_literal_text: String,
    ) -> Option<Box<FloatLiteralMetadata>> {
        let suffix = suffix?;
        let (ast_suffix, ast_kind, suffix_text) = Self::float_literal_suffix_to_ast(suffix);
        let ast_meta = FloatLiteralMetadata::with_kind_and_suffix_text(
            ast_suffix,
            ast_kind,
            suffix_text,
            raw_value_span,
            raw_literal_text,
        );
        Some(Box::new(ast_meta))
    }

    fn make_unit_expr(&self, span: Span) -> Expr {
        Expr {
            kind: ExprKind::Unit,
            span,
        }
    }

    fn make_var_expr(&self, name: impl Into<String>, span: Span) -> Expr {
        Expr {
            kind: ExprKind::Var(name.into()),
            span,
        }
    }

    fn make_unit_block(&self, span: Span) -> Block {
        Block {
            stmts: Vec::new(),
            tail: Some(Box::new(self.make_unit_expr(span))),
            span,
        }
    }

    fn wrap_if_true_expr(&self, then_block: Block, span: Span) -> Expr {
        Expr {
            kind: ExprKind::If {
                cond: Box::new(self.make_bool_expr(true, span)),
                then_block,
                else_block: self.make_unit_block(span),
            },
            span,
        }
    }

    fn for_body_to_stmts(&self, body: Block) -> Vec<Stmt> {
        let mut stmts = body.stmts;
        if let Some(tail) = body.tail {
            stmts.push(Stmt::Expr {
                span: tail.span,
                expr: *tail,
            });
        }
        stmts
    }

    /// `for x in items` steps the hidden iterator `iter` until its `next`
    /// returns no item. `for _ in items` binds each item to a hidden name
    /// and discards it before the body runs, with
    /// `$for_discard_item(item, iter)` (see [`FOR_DISCARD_ITEM_BUILTIN`]).
    fn desugar_for_iter(
        &mut self,
        binding: String,
        iterable: Expr,
        body: Block,
        start: usize,
    ) -> Expr {
        let id = self.next_for_id();
        let span = Span::new(start, body.span.end);
        let iter_name = self.make_for_name("iter", id);
        let step_name = self.make_for_name("step", id);
        let step_item_expr = Expr {
            kind: ExprKind::FieldAccess {
                base: Box::new(self.make_var_expr(step_name.clone(), span)),
                field: "item".to_string(),
            },
            span,
        };
        let step_iter_expr = Expr {
            kind: ExprKind::FieldAccess {
                base: Box::new(self.make_var_expr(step_name.clone(), span)),
                field: "iter".to_string(),
            },
            span,
        };

        let mut some_body_stmts = vec![Stmt::Assign {
            target: iter_name.clone(),
            path: Vec::new(),
            op: None,
            expr: step_iter_expr,
            span,
        }];
        let binding = if binding == DISCARD_BINDING {
            let item_name = self.make_for_name("item", id);
            some_body_stmts.push(Stmt::Expr {
                expr: Expr {
                    kind: ExprKind::Call {
                        is_path: false,
                        callee: Box::new(self.make_var_expr(FOR_DISCARD_ITEM_BUILTIN, span)),
                        args: vec![
                            self.make_var_expr(item_name.clone(), span),
                            self.make_var_expr(iter_name.clone(), span),
                        ],
                        arg_names: Vec::new(),
                        type_args: Vec::new(),
                    },
                    span,
                },
                span,
            });
            item_name
        } else {
            binding
        };
        let body_span = body.span;
        some_body_stmts.extend(self.for_body_to_stmts(body));

        let some_arm_then = Block {
            stmts: some_body_stmts,
            tail: None,
            span: body_span,
        };

        let some_arm = MatchArm {
            pattern: Pattern {
                kind: PatternKind::Variant {
                    name: "Some".to_string(),
                    args: vec![Pattern {
                        kind: PatternKind::Var(binding),
                        span,
                    }],
                },
                span,
            },
            guard: None,
            body: self.wrap_if_true_expr(some_arm_then, span),
            span,
        };

        let none_arm = MatchArm {
            pattern: Pattern {
                kind: PatternKind::Variant {
                    name: "None".to_string(),
                    args: Vec::new(),
                },
                span,
            },
            guard: None,
            body: Expr {
                kind: ExprKind::Break {
                    expr: None,
                    label: None,
                },
                span,
            },
            span,
        };

        let loop_body = Block {
            stmts: vec![
                Stmt::Let {
                    name: step_name.clone(),
                    mutable: false,
                    ty: None,
                    pattern: None,
                    expr: Expr {
                        kind: ExprKind::Call {
                            is_path: false,
                            callee: Box::new(self.make_var_expr("aic_for_next_iter", span)),
                            args: vec![self.make_var_expr(iter_name.clone(), span)],
                            arg_names: Vec::new(),
                            type_args: Vec::new(),
                        },
                        span,
                    },
                    span,
                },
                Stmt::Expr {
                    expr: Expr {
                        kind: ExprKind::Match {
                            expr: Box::new(step_item_expr),
                            arms: vec![some_arm, none_arm],
                        },
                        span,
                    },
                    span,
                },
            ],
            tail: None,
            span,
        };

        let then_block = Block {
            stmts: vec![Stmt::Let {
                name: iter_name.clone(),
                mutable: true,
                ty: None,
                pattern: None,
                expr: Expr {
                    kind: ExprKind::Call {
                        is_path: false,
                        callee: Box::new(self.make_var_expr("aic_for_into_iter", span)),
                        args: vec![iterable],
                        arg_names: Vec::new(),
                        type_args: Vec::new(),
                    },
                    span,
                },
                span,
            }],
            tail: Some(Box::new(Expr {
                kind: ExprKind::Loop {
                    body: loop_body,
                    label: None,
                },
                span,
            })),
            span,
        };

        self.wrap_if_true_expr(then_block, span)
    }

    /// `for i in a..b` counts `cur` from `a` while `cur < end`. `a..=b`
    /// also stops after `end` without computing the value after `end`
    /// (which may not exist): a `done` flag is set instead of stepping at
    /// the end. The step is `cur = $for_range_step(cur)`, the next integer
    /// or `Char` value (see [`FOR_RANGE_STEP_BUILTIN`]).
    fn desugar_for_range(
        &mut self,
        binding: String,
        start_expr: Expr,
        end_expr: Expr,
        inclusive: bool,
        body: Block,
        start: usize,
    ) -> Expr {
        let id = self.next_for_id();
        let span = Span::new(start, body.span.end);
        let cur_name = self.make_for_name("range_cur", id);
        let end_name = self.make_for_name("range_end", id);
        let done_name = self.make_for_name("range_done", id);
        // The step's span is the range `a..b`: a bound type that cannot be
        // counted (E1311) is reported there.
        let bounds_span = Span::new(start_expr.span.start, end_expr.span.end);

        let increment = Stmt::Assign {
            target: cur_name.clone(),
            path: Vec::new(),
            op: None,
            expr: Expr {
                kind: ExprKind::Call {
                    is_path: false,
                    callee: Box::new(self.make_var_expr(FOR_RANGE_STEP_BUILTIN, bounds_span)),
                    args: vec![self.make_var_expr(cur_name.clone(), bounds_span)],
                    arg_names: Vec::new(),
                    type_args: Vec::new(),
                },
                span: bounds_span,
            },
            span,
        };
        let advance = if inclusive {
            // `if cur == end { done = true; } else { cur = $for_range_step(cur); }`
            Stmt::Expr {
                expr: Expr {
                    kind: ExprKind::If {
                        cond: Box::new(Expr {
                            kind: ExprKind::Binary {
                                op: BinOp::Eq,
                                lhs: Box::new(self.make_var_expr(cur_name.clone(), span)),
                                rhs: Box::new(self.make_var_expr(end_name.clone(), span)),
                            },
                            span,
                        }),
                        then_block: Block {
                            stmts: vec![Stmt::Assign {
                                target: done_name.clone(),
                                path: Vec::new(),
                                op: None,
                                expr: Expr {
                                    kind: ExprKind::Bool(true),
                                    span,
                                },
                                span,
                            }],
                            tail: None,
                            span,
                        },
                        else_block: Block {
                            stmts: vec![increment],
                            tail: None,
                            span,
                        },
                    },
                    span,
                },
                span,
            }
        } else {
            increment
        };
        let mut range_then_stmts = vec![
            Stmt::Let {
                name: binding,
                mutable: false,
                ty: None,
                pattern: None,
                expr: self.make_var_expr(cur_name.clone(), span),
                span,
            },
            advance,
        ];
        let body_span = body.span;
        range_then_stmts.extend(self.for_body_to_stmts(body));

        let in_range = Expr {
            kind: ExprKind::Binary {
                op: if inclusive { BinOp::Le } else { BinOp::Lt },
                lhs: Box::new(self.make_var_expr(cur_name.clone(), span)),
                rhs: Box::new(self.make_var_expr(end_name.clone(), span)),
            },
            span,
        };
        let cond = if inclusive {
            // `!done && cur <= end`
            Expr {
                kind: ExprKind::Binary {
                    op: BinOp::And,
                    lhs: Box::new(Expr {
                        kind: ExprKind::Unary {
                            op: UnaryOp::Not,
                            expr: Box::new(self.make_var_expr(done_name.clone(), span)),
                        },
                        span,
                    }),
                    rhs: Box::new(in_range),
                },
                span,
            }
        } else {
            in_range
        };

        let range_if_expr = Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_block: Block {
                    stmts: range_then_stmts,
                    tail: None,
                    span: body_span,
                },
                else_block: Block {
                    stmts: Vec::new(),
                    tail: Some(Box::new(Expr {
                        kind: ExprKind::Break {
                            expr: None,
                            label: None,
                        },
                        span,
                    })),
                    span,
                },
            },
            span,
        };

        let loop_body = Block {
            stmts: vec![Stmt::Expr {
                expr: range_if_expr,
                span,
            }],
            tail: None,
            span,
        };

        let then_block = Block {
            stmts: vec![
                Stmt::Let {
                    name: cur_name,
                    mutable: true,
                    ty: None,
                    pattern: None,
                    expr: start_expr,
                    span,
                },
                Stmt::Let {
                    name: end_name,
                    mutable: false,
                    ty: None,
                    pattern: None,
                    expr: end_expr,
                    span,
                },
            ]
            .into_iter()
            .chain(inclusive.then(|| Stmt::Let {
                name: done_name,
                mutable: true,
                ty: None,
                pattern: None,
                expr: Expr {
                    kind: ExprKind::Bool(false),
                    span,
                },
                span,
            }))
            .collect(),
            tail: Some(Box::new(Expr {
                kind: ExprKind::Loop {
                    body: loop_body,
                    label: None,
                },
                span,
            })),
            span,
        };

        self.wrap_if_true_expr(then_block, span)
    }

    fn break_has_value_start(&self) -> bool {
        !self.at_kind(|k| {
            matches!(
                k,
                TokenKind::Semi
                    | TokenKind::RBrace
                    | TokenKind::RParen
                    | TokenKind::Comma
                    | TokenKind::Eof
            )
        })
    }

    fn parse_match_expr(&mut self) -> Option<Expr> {
        let start = self.current_span().start;
        self.bump(); // match
        let expr = self.parse_expr_before_block()?;
        self.expect(
            |k| matches!(k, TokenKind::LBrace),
            "E1043",
            "expected '{' for match arms",
        )?;
        let mut arms = Vec::new();
        while !self.at_kind(|k| matches!(k, TokenKind::RBrace)) {
            let arm_start = self.current_span().start;
            let pattern = self.parse_pattern()?;
            let guard = if self.at_kind(|k| matches!(k, TokenKind::KwIf)) {
                self.bump();
                Some(self.parse_nested_expr()?)
            } else {
                None
            };
            if self.at_kind(|k| matches!(k, TokenKind::Arrow | TokenKind::Colon)) {
                // `P -> body` or `P: body`: report, fix and keep parsing.
                let span = self.current_span();
                let found = if self.at_kind(|k| matches!(k, TokenKind::Arrow)) {
                    "->"
                } else {
                    ":"
                };
                self.diagnostics.push(
                    Diagnostic::error("E1044", "expected '=>' in match arm", self.file, span)
                        .with_help(format!("match arms use '=>', not '{found}'"))
                        .with_fix(SuggestedFix {
                            message: format!("replace '{found}' with '=>'"),
                            replacement: Some("=>".to_string()),
                            start: Some(span.start),
                            end: Some(span.end),
                            confidence: Confidence::Certain,
                        }),
                );
                self.bump();
            } else {
                self.expect(
                    |k| matches!(k, TokenKind::FatArrow),
                    "E1044",
                    "expected '=>' in match arm",
                )?;
            }
            self.arm_body = Some(self.current_span().start);
            let body = self.parse_nested_expr()?;
            let arm_span = Span::new(arm_start, body.span.end);
            arms.push(MatchArm {
                pattern,
                guard,
                body,
                span: arm_span,
            });
            if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                self.bump();
            } else if !(is_block_like(&arms.last().expect("arm").body)
                && !self.at_kind(|k| matches!(k, TokenKind::RBrace)))
            {
                // The comma after an arm is optional when its body ends in `}`.
                break;
            }
        }
        let close = self.expect(
            |k| matches!(k, TokenKind::RBrace),
            "E1045",
            "expected '}' after match arms",
        )?;
        Some(Expr {
            kind: ExprKind::Match {
                expr: Box::new(expr),
                arms,
            },
            span: Span::new(start, close.end),
        })
    }

    /// Whether the `(`, `-` or `..=` after the `}` of an arm starts the pattern of the next arm.
    /// It does when `=>` follows before the next `,`, which no expression has there.
    fn starts_an_arm(&self) -> bool {
        if !self.at_kind(|k| {
            matches!(
                k,
                TokenKind::LParen | TokenKind::Minus | TokenKind::DotDotEq
            )
        }) {
            return false;
        }
        let mut offset = 0;
        while let Some(token) = self.peek(offset) {
            match &token.kind {
                TokenKind::FatArrow => return true,
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                    let Some(after) = self.after_bracket_pair(offset) else {
                        return false;
                    };
                    offset = after;
                }
                TokenKind::Pipe => {
                    offset = self.after_closure_params(offset).unwrap_or(offset + 1);
                }
                TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Comma
                | TokenKind::Semi
                | TokenKind::Eof => return false,
                _ => offset += 1,
            }
        }
        false
    }

    /// The offset after the second `|` of the parameters of a closure. The `|` at `offset` starts
    /// them when no operand and no pattern ends before it.
    fn after_closure_params(&self, offset: usize) -> Option<usize> {
        // `break 'outer |x| x` has a closure, `continue 'outer | x` has not.
        let before = offset.checked_sub(1)?;
        let before = match self.peek(before)?.kind {
            TokenKind::Label(_) => before.checked_sub(1)?,
            _ => before,
        };
        if matches!(
            self.peek(before)?.kind,
            TokenKind::Ident(_)
                | TokenKind::Underscore
                | TokenKind::Int(_)
                | TokenKind::Float(_)
                | TokenKind::String(_)
                | TokenKind::Template(_)
                | TokenKind::Char(_)
                | TokenKind::KwTrue
                | TokenKind::KwFalse
                | TokenKind::KwNull
                | TokenKind::KwContinue
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Question
                | TokenKind::DotDot
        ) {
            return None;
        }
        let mut offset = offset + 1;
        loop {
            match &self.peek(offset)?.kind {
                TokenKind::Pipe => return Some(offset + 1),
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                    offset = self.after_bracket_pair(offset)?;
                }
                TokenKind::FatArrow
                | TokenKind::RParen
                | TokenKind::RBracket
                | TokenKind::RBrace
                | TokenKind::Semi
                | TokenKind::Eof => return None,
                _ => offset += 1,
            }
        }
    }

    /// See [`Parser::next_arm`].
    fn at_next_arm(&self) -> bool {
        self.next_arm == Some(self.index)
    }

    /// An integer, char or float literal pattern, with an optional `-`.
    fn parse_literal_pattern(&mut self) -> Option<Pattern> {
        let start = self.current_span().start;
        let negative = self.at_kind(|k| matches!(k, TokenKind::Minus));
        if negative {
            self.bump();
        }
        let token = self.current().clone();
        let span = Span::new(start, token.span.end);
        let kind = match token.kind {
            TokenKind::Int(literal) => {
                let meta = Self::typed_int_literal_metadata(
                    literal.suffix,
                    literal.raw_value_span,
                    literal.raw_text,
                );
                PatternKind::Int(IntPatternValue::new(negative, literal.value), meta)
            }
            TokenKind::Float(literal) => PatternKind::Float(if negative {
                -literal.value
            } else {
                literal.value
            }),
            TokenKind::Char(value) if !negative => PatternKind::Char(value),
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "E1310",
                    "expected a number after '-' in a pattern",
                    self.file,
                    token.span,
                ));
                return None;
            }
        };
        self.bump();
        Some(Pattern { kind, span })
    }

    /// The name in a pattern whose first word is the current token, with the module in
    /// front of it and what follows after `::`.
    fn parse_pattern_path(&mut self) -> Option<(String, Span)> {
        let token = self.current().clone();
        let TokenKind::Ident(mut name) = token.kind else {
            return None;
        };
        self.bump();
        // `Enum::Variant` paths name a variant of that enum.
        let mut end = self.parse_module_path(&mut name, token.span.end)?;
        while self.at_kind(|k| matches!(k, TokenKind::ColonColon)) {
            self.bump();
            let (segment, segment_span) =
                self.expect_ident("E1088", "expected path segment after '::'")?;
            name.push_str("::");
            name.push_str(&segment);
            end = segment_span.end;
        }
        Some((name, Span::new(token.span.start, end)))
    }

    /// The bound a literal pattern gives a range pattern.
    fn range_bound(&mut self, literal: &Pattern) -> Option<RangeBound> {
        match &literal.kind {
            PatternKind::Int(value, _) => Some(RangeBound::Int(*value)),
            PatternKind::Char(value) => Some(RangeBound::Char(*value)),
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "E1310",
                    "range pattern bounds must be integer or char literals, or constants",
                    self.file,
                    literal.span,
                ));
                None
            }
        }
    }

    /// The rest of a range pattern at `..` / `..=`: `lo..=hi`, `lo..hi`,
    /// `lo..` or `..=hi`. The type checker compares the kinds of constants.
    fn parse_range_pattern_rest(
        &mut self,
        start: usize,
        lower: Option<RangeBound>,
    ) -> Option<Pattern> {
        let inclusive = self.at_kind(|k| matches!(k, TokenKind::DotDotEq));
        let op_span = self.current_span();
        self.bump(); // .. or ..=
        let has_upper = matches!(
            self.current().kind,
            TokenKind::Int(_) | TokenKind::Char(_) | TokenKind::Float(_)
        ) || (self.at_kind(|k| matches!(k, TokenKind::Minus))
            && matches!(
                self.peek(1).map(|token| &token.kind),
                Some(TokenKind::Int(_) | TokenKind::Float(_))
            ));
        let upper = if self.at_kind(|k| matches!(k, TokenKind::Ident(_))) {
            let (name, span) = self.parse_pattern_path()?;
            Some(RangeBound::Const { name, span })
        } else if has_upper {
            let literal = self.parse_literal_pattern()?;
            Some(self.range_bound(&literal)?)
        } else {
            None
        };
        let problem = match (&lower, &upper) {
            (_, None) if inclusive => Some("`..=` needs an upper bound"),
            (None, _) if !inclusive => Some("a range pattern without a lower bound uses `..=`"),
            (Some(RangeBound::Int(_)), Some(RangeBound::Char(_)))
            | (Some(RangeBound::Char(_)), Some(RangeBound::Int(_))) => {
                Some("range pattern bounds must both be integers or both be chars")
            }
            _ => None,
        };
        if let Some(problem) = problem {
            self.diagnostics.push(Diagnostic::error(
                "E1310",
                format!("invalid range pattern: {problem}"),
                self.file,
                Span::new(start, self.previous_span().end.max(op_span.end)),
            ));
            // Keep parsing the match after the reported pattern.
            return Some(Pattern {
                kind: PatternKind::Wildcard,
                span: Span::new(start, self.previous_span().end),
            });
        }
        Some(Pattern {
            kind: PatternKind::Range {
                start: lower,
                end: upper,
                inclusive,
            },
            span: Span::new(start, self.previous_span().end),
        })
    }

    fn parse_pattern(&mut self) -> Option<Pattern> {
        self.nested(Self::parse_pattern_and_alternatives)
    }

    fn parse_pattern_and_alternatives(&mut self) -> Option<Pattern> {
        let mut patterns = vec![self.parse_pattern_atom()?];
        while self.at_kind(|k| matches!(k, TokenKind::Pipe)) {
            self.bump();
            patterns.push(self.parse_pattern_atom()?);
        }
        if patterns.len() == 1 {
            return patterns.into_iter().next();
        }
        let span = Span::new(
            patterns.first().expect("first pattern").span.start,
            patterns.last().expect("last pattern").span.end,
        );
        Some(Pattern {
            kind: PatternKind::Or { patterns },
            span,
        })
    }

    fn parse_pattern_atom(&mut self) -> Option<Pattern> {
        let token = self.current().clone();
        // Literal patterns that can start a range: `-3`, `7`, `'a'`, `1.5`.
        let starts_literal = match &token.kind {
            TokenKind::Minus => matches!(
                self.peek(1).map(|token| &token.kind),
                Some(TokenKind::Int(_) | TokenKind::Float(_))
            ),
            TokenKind::Int(_) | TokenKind::Char(_) | TokenKind::Float(_) => true,
            _ => false,
        };
        if starts_literal {
            let start = token.span.start;
            let literal = self.parse_literal_pattern()?;
            if !self.at_kind(|k| matches!(k, TokenKind::DotDot | TokenKind::DotDotEq)) {
                return Some(literal);
            }
            let lower = self.range_bound(&literal)?;
            return self.parse_range_pattern_rest(start, Some(lower));
        }
        if matches!(token.kind, TokenKind::DotDotEq | TokenKind::DotDot) {
            return self.parse_range_pattern_rest(token.span.start, None);
        }
        match token.kind {
            TokenKind::Underscore => {
                self.bump();
                Some(Pattern {
                    kind: PatternKind::Wildcard,
                    span: token.span,
                })
            }
            TokenKind::String(value) => {
                self.bump();
                Some(Pattern {
                    kind: PatternKind::String(value),
                    span: token.span,
                })
            }
            TokenKind::KwTrue => {
                self.bump();
                Some(Pattern {
                    kind: PatternKind::Bool(true),
                    span: token.span,
                })
            }
            TokenKind::KwFalse => {
                self.bump();
                Some(Pattern {
                    kind: PatternKind::Bool(false),
                    span: token.span,
                })
            }
            TokenKind::LParen => {
                let start = token.span.start;
                self.bump();
                if self.at_kind(|k| matches!(k, TokenKind::RParen)) {
                    self.bump();
                    return Some(Pattern {
                        kind: PatternKind::Unit,
                        span: Span::new(start, self.previous_span().end),
                    });
                }
                let first = self.parse_pattern()?;
                if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                    self.bump();
                    let mut args = vec![first];
                    while !self.at_kind(|k| matches!(k, TokenKind::RParen)) {
                        args.push(self.parse_pattern()?);
                        if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let close = self.expect(
                        |k| matches!(k, TokenKind::RParen),
                        "E1046",
                        "expected ')' after tuple pattern",
                    )?;
                    return Some(Pattern {
                        kind: PatternKind::Variant {
                            name: TUPLE_INTERNAL_NAME.to_string(),
                            args,
                        },
                        span: Span::new(start, close.end),
                    });
                }
                let close = self.expect(
                    |k| matches!(k, TokenKind::RParen),
                    "E1046",
                    "expected ')' after parenthesized pattern",
                )?;
                Some(Pattern {
                    kind: first.kind,
                    span: Span::new(start, close.end),
                })
            }
            TokenKind::Ident(name)
                if matches!(self.peek(1).map(|token| &token.kind), Some(TokenKind::At)) =>
            {
                self.bump(); // name
                self.bump(); // @
                let inner = self.parse_pattern_atom()?;
                let span = Span::new(token.span.start, inner.span.end);
                Some(Pattern {
                    kind: PatternKind::Binding {
                        name,
                        pattern: Box::new(inner),
                    },
                    span,
                })
            }
            TokenKind::Ident(_) => {
                let (name, name_span) = self.parse_pattern_path()?;
                let qualified = name.contains("::") || name.contains('.');
                if self.at_kind(|k| matches!(k, TokenKind::DotDot | TokenKind::DotDotEq)) {
                    // No variable can be a bound, so each name is a constant.
                    let start = name_span.start;
                    let lower = RangeBound::Const {
                        name,
                        span: name_span,
                    };
                    return self.parse_range_pattern_rest(start, Some(lower));
                }
                if self.at_kind(|k| matches!(k, TokenKind::LBrace)) {
                    let start = name_span.start;
                    self.bump();
                    let mut fields = Vec::new();
                    let mut has_rest = false;
                    while !self.at_kind(|k| matches!(k, TokenKind::RBrace)) {
                        if self.at_kind(|k| matches!(k, TokenKind::DotDot)) {
                            has_rest = true;
                            self.bump();
                            if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                                self.bump();
                            }
                            break;
                        }
                        let (field_name, field_span) =
                            self.expect_ident("E1049", "expected struct pattern field")?;
                        let pattern = if self.at_kind(|k| matches!(k, TokenKind::Colon)) {
                            self.bump();
                            self.parse_pattern()?
                        } else {
                            Pattern {
                                kind: PatternKind::Var(field_name.clone()),
                                span: field_span,
                            }
                        };
                        fields.push(StructPatternField {
                            name: field_name,
                            pattern,
                        });
                        if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let close = self.expect(
                        |k| matches!(k, TokenKind::RBrace),
                        "E1047",
                        "expected '}' after struct pattern",
                    )?;
                    Some(Pattern {
                        kind: PatternKind::Struct {
                            name,
                            fields,
                            has_rest,
                        },
                        span: Span::new(start, close.end),
                    })
                } else if self.at_kind(|k| matches!(k, TokenKind::LParen)) {
                    let start = name_span.start;
                    self.bump();
                    let mut args = Vec::new();
                    while !self.at_kind(|k| matches!(k, TokenKind::RParen)) {
                        args.push(self.parse_pattern()?);
                        if self.at_kind(|k| matches!(k, TokenKind::Comma)) {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let close = self.expect(
                        |k| matches!(k, TokenKind::RParen),
                        "E1047",
                        "expected ')' after variant pattern",
                    )?;
                    let span = Span::new(start, close.end);
                    // `V(a, b)` matches the tuple payload of a multi-field
                    // variant: `V((a, b))`.
                    let args = if args.len() > 1 {
                        vec![Pattern {
                            kind: PatternKind::Variant {
                                name: TUPLE_INTERNAL_NAME.to_string(),
                                args,
                            },
                            span,
                        }]
                    } else {
                        args
                    };
                    Some(Pattern {
                        kind: PatternKind::Variant { name, args },
                        span,
                    })
                } else if qualified
                    || name
                        .chars()
                        .next()
                        .map(|c| c.is_uppercase())
                        .unwrap_or(false)
                {
                    Some(Pattern {
                        kind: PatternKind::Variant {
                            name,
                            args: Vec::new(),
                        },
                        span: name_span,
                    })
                } else {
                    Some(Pattern {
                        kind: PatternKind::Var(name),
                        span: name_span,
                    })
                }
            }
            _ => {
                self.diagnostics.push(Diagnostic::error(
                    "E1048",
                    "expected match pattern",
                    self.file,
                    token.span,
                ));
                None
            }
        }
    }

    fn parse_path(&mut self) -> Option<(Vec<String>, Span)> {
        let (first, first_span) = self.read_ident("E1049", "expected path segment", true)?;
        let mut path = vec![first];
        let mut end = first_span.end;
        while self.at_kind(|k| matches!(k, TokenKind::Dot)) {
            self.bump();
            let (segment, span) = self.read_ident("E1050", "expected path segment", true)?;
            path.push(segment);
            end = span.end;
        }
        Some((path, Span::new(first_span.start, end)))
    }

    fn at_function_spec(&self) -> bool {
        let is_spec = self.at_kind(|k| matches!(k, TokenKind::Ident(name) if name == "spec"));
        let next = self.peek(1).map(|token| &token.kind);
        is_spec && matches!(next, Some(TokenKind::KwFn))
    }

    /// Reports a `spec fn`, which only `liyana synthesize` reads, and skips all of it.
    fn report_function_spec(&mut self) {
        let start = self.current_span();
        let name = match self.peek(2).map(|token| &token.kind) {
            Some(TokenKind::Ident(name)) => name.clone(),
            _ => "<name>".to_string(),
        };
        self.diagnostics.push(
            Diagnostic::error(
                "E1003",
                format!("`spec fn {name}` describes a function, and is no part of a program"),
                self.file,
                start,
            )
            .with_help(format!(
                "`liyana synthesize --from spec {name}` writes the function and its tests from it"
            )),
        );
        let mut depth = 0usize;
        while !self.at_kind(|k| matches!(k, TokenKind::Eof)) {
            let kind = self.current().kind.clone();
            self.bump();
            match kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace if depth <= 1 => break,
                TokenKind::RBrace => depth -= 1,
                _ => {}
            }
        }
    }

    fn recover_item(&mut self) {
        while !self.at_kind(|k| matches!(k, TokenKind::Eof)) {
            if self.at_kind(|k| {
                matches!(
                    k,
                    TokenKind::KwAsync
                        | TokenKind::KwFn
                        | TokenKind::KwType
                        | TokenKind::KwConst
                        | TokenKind::KwExtern
                        | TokenKind::KwUnsafe
                        | TokenKind::KwStruct
                        | TokenKind::KwEnum
                        | TokenKind::KwTrait
                        | TokenKind::KwImpl
                        // An attribute belongs to the next item.
                        | TokenKind::Hash
                )
            }) || self.at_newtype_declaration()
                || self.at_function_spec()
            {
                break;
            }
            self.bump();
        }
    }

    /// Reports `type`/`const` members of a trait or impl block, which are not
    /// supported yet. Returns true when such a member starts at the current token.
    /// Skips the rest of a malformed trait or impl member.
    ///
    /// Recovery always makes progress: it consumes at least one token when the
    /// member consumed nothing. It skips balanced `{ ... }` blocks and stops at
    /// the container's closing `}`, after a `;`, after a skipped block, or before
    /// the next member or module-level item.
    fn recover_member(&mut self, member_start: usize) {
        let mut consumed = self.index > member_start;
        let mut depth = 0usize;
        while !self.at_kind(|k| matches!(k, TokenKind::Eof)) {
            if depth == 0 {
                if self.at_kind(|k| matches!(k, TokenKind::RBrace)) {
                    break;
                }
                if self.at_kind(|k| matches!(k, TokenKind::Semi)) {
                    self.bump();
                    break;
                }
                if consumed && (self.at_member_start() || self.at_container_terminator()) {
                    break;
                }
            }
            if self.at_kind(|k| matches!(k, TokenKind::LBrace)) {
                depth += 1;
            } else if self.at_kind(|k| matches!(k, TokenKind::RBrace)) {
                depth -= 1;
                if depth == 0 {
                    self.bump();
                    break;
                }
            }
            self.bump();
            consumed = true;
        }
    }

    fn at_member_start(&self) -> bool {
        self.at_kind(|k| {
            matches!(
                k,
                TokenKind::KwFn
                    | TokenKind::KwAsync
                    | TokenKind::KwUnsafe
                    | TokenKind::KwType
                    | TokenKind::KwConst
                    | TokenKind::KwPub
                    | TokenKind::KwPriv
            )
        }) || (self.at_kind(|k| matches!(k, TokenKind::Hash))
            && self
                .peek(1)
                .map(|token| matches!(token.kind, TokenKind::LBracket))
                .unwrap_or(false))
    }

    /// Tokens that can only start a module-level item, never a trait/impl member.
    fn at_container_terminator(&self) -> bool {
        self.at_kind(|k| {
            matches!(
                k,
                TokenKind::KwStruct
                    | TokenKind::KwEnum
                    | TokenKind::KwTrait
                    | TokenKind::KwImpl
                    | TokenKind::KwExtern
                    | TokenKind::KwIntrinsic
                    | TokenKind::KwModule
                    | TokenKind::KwImport
            )
        })
    }

    fn recover_statement(&mut self) {
        while !self.at_kind(|k| matches!(k, TokenKind::Eof | TokenKind::RBrace)) {
            if self.at_kind(|k| matches!(k, TokenKind::Semi)) {
                self.bump();
                break;
            }
            if self
                .at_kind(|k| matches!(k, TokenKind::KwLet | TokenKind::KwReturn | TokenKind::KwFor))
            {
                break;
            }
            self.bump();
        }
    }

    /// Returns `true` at `name`, `name.field...`, `name[index]...`, `*place` or
    /// `(*place)...` followed by an assignment operator.
    fn at_assignment_stmt_start(&self) -> bool {
        let mut offset = 0;
        let mut open = 0usize;
        loop {
            match self.peek(offset).map(|token| &token.kind) {
                Some(TokenKind::Star) => offset += 1,
                Some(TokenKind::LParen)
                    if matches!(
                        self.peek(offset + 1).map(|token| &token.kind),
                        Some(TokenKind::Star)
                    ) =>
                {
                    open += 1;
                    offset += 2;
                }
                Some(TokenKind::Ident(_)) => break,
                _ => return false,
            }
        }
        offset += 1;
        loop {
            match self.peek(offset).map(|token| &token.kind) {
                Some(TokenKind::Dot) => {
                    let is_projection = matches!(
                        self.peek(offset + 1).map(|token| &token.kind),
                        Some(TokenKind::Ident(_) | TokenKind::Int(_) | TokenKind::Float(_))
                    );
                    if !is_projection {
                        return false;
                    }
                    offset += 2;
                }
                Some(TokenKind::LBracket) => match self.after_bracket_pair(offset) {
                    Some(after) => offset = after,
                    None => return false,
                },
                Some(TokenKind::RParen) if open > 0 => {
                    open -= 1;
                    offset += 1;
                }
                Some(_) if open > 0 => return false,
                Some(kind) => return assignment_operator(kind).is_some(),
                None => return false,
            }
        }
    }

    /// The offset just after the bracket pair that opens at `offset`, or
    /// `None` when the brackets inside it do not match or a `;` outside a
    /// `{ .. }` block ends the statement first.
    fn after_bracket_pair(&self, mut offset: usize) -> Option<usize> {
        let mut closers = Vec::new();
        loop {
            match &self.peek(offset)?.kind {
                TokenKind::LParen => closers.push(TokenKind::RParen),
                TokenKind::LBracket => closers.push(TokenKind::RBracket),
                TokenKind::LBrace => closers.push(TokenKind::RBrace),
                kind @ (TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace) => {
                    if closers.pop().as_ref() != Some(kind) {
                        return None;
                    }
                }
                TokenKind::Semi if closers.last() != Some(&TokenKind::RBrace) => return None,
                TokenKind::Eof => return None,
                _ => {}
            }
            offset += 1;
            if closers.is_empty() {
                return Some(offset);
            }
        }
    }

    /// Whether a `{` follows the path `name` and starts a struct literal
    /// (see `BraceContext`). A qualified path in a head (`match E::V { .. }`)
    /// needs parentheses to be one.
    fn at_struct_literal_body(&self, name: &str, offset: usize) -> bool {
        if !self.looks_like_struct_literal(offset) {
            return false;
        }
        let qualified = name.contains("::");
        match self.braces {
            BraceContext::Operand => true,
            BraceContext::Invariant => !qualified,
            BraceContext::BeforeBlock => {
                let empty = matches!(self.kind_after(offset + 1), Some(TokenKind::RBrace));
                !qualified && !empty
            }
            BraceContext::BeforeBlockOnly => false,
        }
    }

    /// Whether the `{` after the path `name` in a head can only be a struct
    /// literal, but needs parentheses there: `name { field: .. }` cannot be a block.
    fn at_struct_literal_without_parentheses(&self, name: &str, offset: usize) -> bool {
        let in_head = matches!(
            self.braces,
            BraceContext::BeforeBlock | BraceContext::BeforeBlockOnly
        );
        in_head
            && self.looks_like_struct_literal(offset)
            && !matches!(self.kind_after(offset + 1), Some(TokenKind::RBrace))
            && !self.at_struct_literal_body(name, offset)
    }

    fn report_struct_literal_without_parentheses(&mut self, name: &str, span: Span) {
        let insert = |text: &str, at: usize| SuggestedFix {
            message: format!("insert '{text}'"),
            replacement: Some(text.to_string()),
            start: Some(at),
            end: Some(at),
            confidence: Confidence::Certain,
        };
        self.diagnostics.push(
            Diagnostic::error(
                "E1377",
                "a struct literal before a block needs parentheses",
                self.file,
                span,
            )
            .with_help(format!(
                "write `({name} {{ .. }})`, because the `{{` after a name starts the block here"
            ))
            .with_fix(insert("(", span.start))
            .with_fix(insert(")", span.end)),
        );
    }

    fn looks_like_struct_literal(&self, offset: usize) -> bool {
        // The token is expected to be '{' after an identifier.
        if !matches!(self.kind_after(offset), Some(TokenKind::LBrace)) {
            return false;
        }
        match self.kind_after(offset + 1) {
            Some(TokenKind::RBrace) => true,
            Some(TokenKind::Ident(_)) => {
                matches!(self.kind_after(offset + 2), Some(TokenKind::Colon))
            }
            _ => false,
        }
    }

    /// `->` before a return type. `fn f(): Int` (a `:` as in TypeScript or
    /// Python) and `fn f() Int` get a fix and parsing goes on as if `->`
    /// were there.
    fn expect_return_arrow(&mut self, message: &str) -> Option<Span> {
        if self.at_kind(|k| matches!(k, TokenKind::Arrow)) {
            let span = self.current_span();
            self.bump();
            return Some(span);
        }
        let span = self.current_span();
        let (fix, consume) = match &self.current().kind {
            TokenKind::Colon => (
                SuggestedFix {
                    message: "replace ':' with '->'".to_string(),
                    replacement: Some("->".to_string()),
                    start: Some(span.start),
                    end: Some(span.end),
                    confidence: Confidence::Certain,
                },
                true,
            ),
            TokenKind::Ident(_) | TokenKind::LParen => (
                SuggestedFix {
                    message: "insert '->' before the return type".to_string(),
                    replacement: Some("-> ".to_string()),
                    start: Some(span.start),
                    end: Some(span.start),
                    confidence: Confidence::Certain,
                },
                false,
            ),
            _ => {
                self.diagnostics
                    .push(Diagnostic::error("E1006", message, self.file, span));
                return None;
            }
        };
        self.diagnostics.push(
            Diagnostic::error("E1006", message, self.file, span)
                .with_help("write the return type after '->': `fn name(..) -> Int`")
                .with_fix(fix),
        );
        if consume {
            self.bump();
        }
        Some(span)
    }

    /// `x++;` or `x--;` (C, Java, JavaScript): reports E1325 with a fix to
    /// `x += 1;` / `x -= 1;` and returns that assignment.
    fn recover_increment_stmt(&mut self) -> Option<Stmt> {
        let TokenKind::Ident(name) = self.current().kind.clone() else {
            return None;
        };
        let target_span = self.current_span();
        let (first, second) = (self.peek(1)?.clone(), self.peek(2)?.clone());
        let op = match (&first.kind, &second.kind) {
            (TokenKind::Plus, TokenKind::Plus) => BinOp::Add,
            (TokenKind::Minus, TokenKind::Minus) => BinOp::Sub,
            _ => return None,
        };
        let adjacent = first.span.start == target_span.end && second.span.start == first.span.end;
        let ends_stmt = matches!(
            self.peek(3).map(|t| &t.kind),
            Some(TokenKind::Semi | TokenKind::RBrace)
        );
        if !adjacent || !ends_stmt {
            return None;
        }
        let (written, replacement) = match op {
            BinOp::Add => ("++", " += 1"),
            _ => ("--", " -= 1"),
        };
        let op_span = Span::new(first.span.start, second.span.end);
        self.diagnostics.push(
            Diagnostic::error(
                "E1325",
                format!("`{name}{written}` is not supported: write `{name}{replacement}`"),
                self.file,
                Span::new(target_span.start, op_span.end),
            )
            .with_help("Liyana has no increment or decrement operators")
            .with_fix(SuggestedFix {
                message: format!("replace '{written}' with '{}'", replacement.trim()),
                replacement: Some(replacement.to_string()),
                start: Some(op_span.start),
                end: Some(op_span.end),
                confidence: Confidence::Certain,
            }),
        );
        self.bump(); // name
        self.bump(); // first
        self.bump(); // second
        let mut end = op_span.end;
        if self.at_kind(|k| matches!(k, TokenKind::Semi)) {
            end = self.current_span().end;
            self.bump();
        }
        Some(Stmt::Assign {
            target: name,
            path: Vec::new(),
            op: Some(op),
            expr: Expr {
                kind: ExprKind::Int(1, None),
                span: op_span,
            },
            span: Span::new(target_span.start, end),
        })
    }

    /// `var x = ..` (JavaScript, Kotlin, Swift): reports E1325 with a fix to
    /// `let mut x = ..` and rewrites the tokens so the `let` parses.
    fn recover_var_keyword(&mut self) {
        let is_var = matches!(&self.current().kind, TokenKind::Ident(name) if name == "var")
            && matches!(self.peek(1).map(|t| &t.kind), Some(TokenKind::Ident(_)))
            && matches!(
                self.peek(2).map(|t| &t.kind),
                Some(TokenKind::Eq | TokenKind::Colon)
            );
        if !is_var || self.budget_exhausted() {
            return;
        }
        let span = self.current_span();
        self.diagnostics.push(
            Diagnostic::error(
                "E1325",
                "`var` is not a keyword: declare a mutable binding with `let mut`",
                self.file,
                span,
            )
            .with_help("write `let mut name = value;` (or `let` when it never changes)")
            .with_fix(SuggestedFix {
                message: "replace 'var' with 'let mut'".to_string(),
                replacement: Some("let mut".to_string()),
                start: Some(span.start),
                end: Some(span.end),
                confidence: Confidence::Certain,
            }),
        );
        self.tokens[self.index].kind = TokenKind::KwLet;
        self.tokens.insert(
            self.index + 1,
            Token {
                kind: TokenKind::KwMut,
                span: Span::new(span.end, span.end),
            },
        );
    }

    /// `elif` (Python) after an `if` block: reports E1325 with a fix to
    /// `else if` and turns the token into `if`. Returns true when it did.
    fn recover_elif_keyword(&mut self) -> bool {
        let is_elif = matches!(&self.current().kind, TokenKind::Ident(name) if name == "elif" || name == "elsif" || name == "elseif")
            // `elif = 1;` or `elif.x` after an `if` statement is a binding.
            && !matches!(
                self.peek(1).map(|t| &t.kind),
                Some(TokenKind::Eq | TokenKind::Semi | TokenKind::Dot | TokenKind::LParen)
            );
        if !is_elif || self.budget_exhausted() {
            return false;
        }
        let span = self.current_span();
        let written = match &self.current().kind {
            TokenKind::Ident(name) => name.clone(),
            _ => unreachable!(),
        };
        self.diagnostics.push(
            Diagnostic::error(
                "E1325",
                format!("`{written}` is not a keyword: write `else if`"),
                self.file,
                span,
            )
            .with_fix(SuggestedFix {
                message: format!("replace '{written}' with 'else if'"),
                replacement: Some("else if".to_string()),
                start: Some(span.start),
                end: Some(span.end),
                confidence: Confidence::Certain,
            }),
        );
        self.tokens[self.index].kind = TokenKind::KwIf;
        true
    }

    /// `impl Trait for Type` (Rust): Liyana writes `impl Trait[Type]`.
    /// Reports E1324 with a fix and returns the corrected head type, so the
    /// block parses as a trait implementation.
    fn recover_impl_trait_for(&mut self, trait_ty: TypeExpr) -> Option<TypeExpr> {
        let for_span = self.current_span();
        self.bump(); // for
        let target = self.parse_type()?;
        let TypeKind::Named { name, args } = &trait_ty.kind else {
            self.diagnostics.push(Diagnostic::error(
                "E1324",
                "trait implementations are written `impl Trait[Type] { .. }`, not `impl Trait for Type`",
                self.file,
                Span::new(trait_ty.span.start, target.span.end),
            ));
            return None;
        };
        let target_text = render_type_expr(&target);
        let mut diag = Diagnostic::error(
            "E1324",
            format!(
                "trait implementations are written `impl {name}[{target_text}] {{ .. }}`, not `impl {name} for {target_text}`"
            ),
            self.file,
            Span::new(for_span.start, target.span.end),
        )
        .with_help("put the implementing type in the trait's type arguments");
        let mut corrected_args = args.clone();
        if args.is_empty() {
            diag = diag.with_fix(SuggestedFix {
                message: format!("write `impl {name}[{target_text}]`"),
                replacement: Some(format!("[{target_text}]")),
                start: Some(trait_ty.span.end),
                end: Some(target.span.end),
                confidence: Confidence::Certain,
            });
        }
        corrected_args.insert(0, target.clone());
        self.diagnostics.push(diag);
        Some(TypeExpr {
            kind: TypeKind::Named {
                name: name.clone(),
                args: corrected_args,
            },
            span: Span::new(trait_ty.span.start, target.span.end),
        })
    }

    /// Closes `<..>` type arguments: `>` closes one level; `>>` and `>>>`
    /// close two and three, so the extra closers are queued in
    /// `pending_angle_closes` by byte offset.
    fn expect_angle_close(&mut self) -> Option<usize> {
        if let Some(offset) = self.pending_angle_closes.pop() {
            return Some(offset);
        }
        let span = self.current_span();
        let width = match self.current().kind {
            TokenKind::Gt => 1,
            TokenKind::RShift => 2,
            TokenKind::URShift => 3,
            _ => return None,
        };
        self.bump();
        // Inner levels close first: the last character closes the outermost.
        for offset in (span.start + 1..span.start + width).rev() {
            self.pending_angle_closes.push(offset);
        }
        Some(span.start)
    }

    fn expect_ident(&mut self, code: &str, message: &str) -> Option<(String, Span)> {
        self.read_ident(code, message, false)
    }

    // The parser does not rewind. A later macro diagnostic can still look for
    // an earlier function by name, and a declaration scan can replay its paths.
    // Failed reads leave the token intact for recovery.
    fn read_ident(&mut self, code: &str, message: &str, keep_path: bool) -> Option<(String, Span)> {
        let index = self.current_index();
        let follows_fn = index > 0 && self.tokens[index - 1].kind == TokenKind::KwFn;
        let token = &mut self.tokens[index];
        let span = token.span;
        let TokenKind::Ident(name) = &mut token.kind else {
            self.diagnostics
                .push(Diagnostic::error(code, message, self.file, span));
            return None;
        };
        let name = if keep_path || follows_fn {
            name.clone()
        } else {
            std::mem::take(name)
        };
        self.bump();
        Some((name, span))
    }

    fn expect(
        &mut self,
        predicate: impl Fn(&TokenKind) -> bool,
        code: &str,
        message: &str,
    ) -> Option<Span> {
        if predicate(&self.current().kind) {
            let span = self.current().span;
            self.bump();
            Some(span)
        } else {
            let span = self.current().span;
            self.diagnostics
                .push(Diagnostic::error(code, message, self.file, span));
            None
        }
    }

    /// `total` is a contextual keyword: it is a modifier only when a
    /// function declaration follows (`total fn`, `total unsafe fn`) or a
    /// modifier that cannot be total (`async`, `extern`, `intrinsic`), so
    /// `total` stays usable as a name.
    fn at_total_modifier(&self) -> bool {
        matches!(&self.current().kind, TokenKind::Ident(name) if name == "total")
            && matches!(
                self.peek(1).map(|token| &token.kind),
                Some(
                    TokenKind::KwFn
                        | TokenKind::KwUnsafe
                        | TokenKind::KwAsync
                        | TokenKind::KwExtern
                        | TokenKind::KwIntrinsic
                )
            )
    }

    /// Consumes a `total` modifier before a function or method. Returns its
    /// span when the declaration can be total (`fn`, `unsafe fn`). Before
    /// `async`, `extern` or `intrinsic` it reports E1371, consumes the
    /// modifier and returns `None`, so the declaration still parses.
    fn parse_total_modifier(&mut self, what: &str) -> Option<Span> {
        if !self.at_total_modifier() {
            return None;
        }
        let span = self.current_span();
        let next = self.peek(1).map(|token| (token.kind.clone(), token.span));
        self.bump();
        let (kind, next_span) = next?;
        let reason = match kind {
            TokenKind::KwAsync => "an async function can wait forever on `await`",
            TokenKind::KwExtern => "the compiler cannot see whether foreign code returns",
            TokenKind::KwIntrinsic => "the compiler cannot see whether a runtime intrinsic returns",
            _ => return Some(span),
        };
        self.diagnostics.push(
            Diagnostic::error(
                "E1371",
                format!("`total` cannot mark this {what}: {reason}"),
                self.file,
                span,
            )
            .with_help("`total` applies to `fn` and `unsafe fn` declarations; remove it here")
            .with_fix(SuggestedFix {
                message: "remove `total`".to_string(),
                replacement: Some(String::new()),
                start: Some(span.start),
                end: Some(next_span.start),
                confidence: Confidence::Certain,
            }),
        );
        None
    }

    fn at_kind(&self, predicate: impl Fn(&TokenKind) -> bool) -> bool {
        predicate(&self.current().kind)
    }

    fn current(&self) -> &Token {
        &self.tokens[self.current_index()]
    }

    // Reads that take ownership must charge the same step as current().
    fn current_index(&self) -> usize {
        let last = self.tokens.len().saturating_sub(1);
        let steps = self.steps.get().saturating_add(1);
        self.steps.set(steps);
        if steps == self.step_budget + 1 {
            self.stuck_at.set(self.index.min(last));
        }
        if self.budget_exhausted() {
            return last;
        }
        self.index.min(last)
    }

    fn peek(&self, n: usize) -> Option<&Token> {
        if self.budget_exhausted() {
            return self.tokens.last();
        }
        self.tokens.get(self.index + n)
    }

    fn current_span(&self) -> Span {
        self.current().span
    }

    fn previous_span(&self) -> Span {
        let idx = self.index.saturating_sub(1);
        self.tokens[idx].span
    }

    fn bump(&mut self) {
        if self.budget_exhausted() {
            self.index = self.tokens.len().saturating_sub(1);
            return;
        }
        if self.index < self.tokens.len().saturating_sub(1) {
            self.index += 1;
        }
    }
}

/// Source form of a parsed type, for fixes that move a type to another
/// place (`impl Show for Point` -> `impl Show[Point]`).
fn render_type_expr(ty: &TypeExpr) -> String {
    if let Some((owner, name)) = associated_type(ty) {
        return format!("{}::{name}", render_type_expr(owner));
    }
    match &ty.kind {
        TypeKind::Unit => "()".to_string(),
        TypeKind::Hole => "_".to_string(),
        TypeKind::DynTrait { trait_name } => format!("dyn {trait_name}"),
        TypeKind::Named { name, args } if name == TUPLE_INTERNAL_NAME => format!(
            "({})",
            args.iter()
                .map(render_type_expr)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        TypeKind::Named { name, args } if name == "Fn" => {
            function_type_text(args, render_type_expr)
        }
        TypeKind::WithEffects { result, .. } => render_type_expr(result),
        TypeKind::Named { name, args } if args.is_empty() => name.clone(),
        TypeKind::Named { name, args } => format!(
            "{name}[{}]",
            args.iter()
                .map(render_type_expr)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The help for `f"{x:.3}"`. `specifier` is the text behind the colon.
fn format_specifier_help(value: &str, specifier: &str) -> String {
    let specifier = specifier.trim();
    let (function, others) = match specifier.ends_with(['e', 'E']) {
        true => (
            "float_to_exponent",
            "always writes an exponent, and `string.float_to_fixed` writes none",
        ),
        false => (
            "float_to_fixed",
            "writes a number of digits after the point, `string.float_to_precision` a number of \
             significant digits, and `string.float_to_exponent` always an exponent",
        ),
    };
    let digits = specifier
        .trim_end_matches(['f', 'e', 'E'])
        .strip_prefix('.');
    let decimals = digits.and_then(|digits| digits.parse::<u16>().ok());
    format!(
        "call a function in the braces, after `import std.string;`: `string.{function}({}, {})` \
         {others}",
        value.trim(),
        decimals.unwrap_or(2)
    )
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::ast::{
        BinOp, Expr, ExprKind, FloatLiteralSuffix, FloatLiteralWidth, IntLiteralSignedness,
        IntLiteralSuffix, IntLiteralWidth, Item, PatternKind, Stmt, TypeKind,
    };

    #[test]
    fn consumed_local_names_move_but_headers_are_replayable() {
        use crate::lexer::{recorded::lex, TokenKind};

        let source = "module app.main; import a.b; // λ\nfn f(value: Int) -> Int { value }";
        let (tokens, errors) = lex(source, "test.aic");
        assert!(errors.is_empty());
        let names = tokens
            .iter()
            .filter_map(|it| match &it.kind {
                TokenKind::Ident(text) if text == "value" => Some(text.as_ptr()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut parser = super::Parser::new("test.aic", tokens);
        parser.source = source;
        let program = parser.parse_program().expect("program");
        assert!(parser.diagnostics.is_empty());
        let Item::Function(f) = &program.items[0] else {
            panic!("expected function")
        };
        let tail = f.body.tail.as_ref().expect("tail");
        let ExprKind::Var(value) = &tail.kind else {
            panic!("expected variable")
        };
        assert_eq!(names, [f.params[0].name.as_ptr(), value.as_ptr()]);
        assert_eq!(&source[tail.span.start..tail.span.end], value);
        let kept = parser
            .tokens
            .iter()
            .filter_map(|token| match &token.kind {
                TokenKind::Ident(text) if !text.is_empty() => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(kept, ["app", "main", "a", "b", "f"]);
    }

    #[test]
    fn failed_name_reads_leave_literals_and_the_step_budget_intact() {
        let (tokens, _) = crate::lexer::recorded::lex("12_345u64", "test.aic");
        let mut parser = super::Parser::new("test.aic", tokens.clone());
        assert!(parser.expect_ident("E1049", "expected name").is_none());
        assert_eq!(parser.tokens, tokens);
        assert_eq!(parser.stats().steps, 1);
        parser.step_budget = 1;
        assert!(matches!(parser.primary_token().kind, super::TokenKind::Eof));
        assert_eq!(parser.tokens, tokens);
        assert!(parser.stats().budget_exhausted);
    }

    fn body_stmts(src: &str) -> Vec<Stmt> {
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(f) = &program.items[0] else {
            panic!("expected function");
        };
        f.body.stmts.clone()
    }

    fn rendered_place(stmt: &Stmt) -> String {
        let Stmt::Assign { target, path, .. } = stmt else {
            panic!("expected assignment, found {stmt:?}");
        };
        let mut out = target.clone();
        for projection in path {
            match projection {
                crate::ast::PlaceProjection::Field { name, .. } => {
                    out.push('.');
                    out.push_str(name);
                }
                crate::ast::PlaceProjection::Index { .. } => out.push_str("[_]"),
            }
        }
        out
    }

    #[test]
    fn parses_place_assignment_targets() {
        let stmts = body_stmts(
            "fn f() -> () { p.x = 1; p.a.b = 2; t.0 = 3; t.1.0 = 4; v[i + 1] = 5; items[0].qty = 6; self.n |= 7; x = 8; }",
        );
        let places = stmts.iter().map(rendered_place).collect::<Vec<_>>();
        assert_eq!(
            places,
            [
                "p.x",
                "p.a.b",
                "t.0",
                "t.1.0",
                "v[_]",
                "items[_].qty",
                "self.n",
                "x"
            ]
        );
        // `self.n |= 7` keeps its operator; the value is the right operand.
        let Stmt::Assign { op, expr, .. } = &stmts[6] else {
            panic!("expected assignment");
        };
        assert_eq!(*op, Some(BinOp::BitOr));
        assert!(matches!(&expr.kind, ExprKind::Int(7, ..)));
    }

    #[test]
    fn a_star_reads_and_writes_the_value_in_a_box() {
        let stmts = body_stmts(
            "fn f() -> () { *b = 1; (*b).x += 2; (**b).v[0] = 3; if a { 1 } else { 2 }\n*b = 4; while a { x; } (*b).x = 5; if a { 1 } else { 2 }\n*b; x * *b; *b.x; }",
        );
        assert_eq!(
            stmts
                .iter()
                .filter(|stmt| matches!(stmt, Stmt::Assign { .. }))
                .map(rendered_place)
                .collect::<Vec<_>>(),
            ["b.*", "b.*.x", "b.*.*.v[_]", "b.*", "b.*.x"]
        );
        let exprs = stmts
            .iter()
            .filter_map(|stmt| match stmt {
                Stmt::Expr { expr, .. } => Some(&expr.kind),
                _ => None,
            })
            .collect::<Vec<_>>();
        let is_deref =
            |kind: &ExprKind| matches!(kind, ExprKind::FieldAccess { field, .. } if field == "*");
        // The `*` on the line after a block starts a statement of its own.
        assert_eq!(exprs.len(), 6, "{exprs:#?}");
        assert!(is_deref(exprs[3]));
        assert!(
            matches!(exprs[4], ExprKind::Binary { op: BinOp::Mul, rhs, .. } if is_deref(&rhs.kind))
        );
        assert!(
            matches!(exprs[5], ExprKind::FieldAccess { base, field } if field == "*"
                && matches!(&base.kind, ExprKind::FieldAccess { field, .. } if field == "x"))
        );
    }

    #[test]
    fn parses_every_compound_assignment_operator() {
        let stmts = body_stmts(
            "fn f() -> () { x += 1; x -= 1; x *= 1; x /= 1; x %= 1; x &= 1; x |= 1; x ^= 1; x <<= 1; x >>= 1; x >>>= 1; v[0] += 1; x = 1; }",
        );
        let ops = stmts
            .iter()
            .map(|stmt| match stmt {
                Stmt::Assign { op, .. } => *op,
                other => panic!("expected assignment, found {other:?}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            ops,
            [
                Some(BinOp::Add),
                Some(BinOp::Sub),
                Some(BinOp::Mul),
                Some(BinOp::Div),
                Some(BinOp::Mod),
                Some(BinOp::BitAnd),
                Some(BinOp::BitOr),
                Some(BinOp::BitXor),
                Some(BinOp::Shl),
                Some(BinOp::Shr),
                Some(BinOp::Ushr),
                Some(BinOp::Add),
                None,
            ]
        );
        // `x + = 1` is not an assignment operator.
        let (_, diagnostics) = parse("fn f() -> () { x + = 1; }", "test.aic");
        assert!(!diagnostics.is_empty());
    }

    #[test]
    fn place_assignment_lookahead_leaves_expressions_alone() {
        // Comparisons and method calls are expression statements.
        let stmts = body_stmts("fn f() -> () { p.x == 1; p.go(); p.a.b < 2; }");
        assert!(
            stmts.iter().all(|stmt| matches!(stmt, Stmt::Expr { .. })),
            "{stmts:#?}"
        );
    }

    #[test]
    fn nested_tuple_index_reads_parse() {
        let (program, diagnostics) =
            parse("fn f(t: (Int, (Int, Int))) -> Int { t.1.0 }", "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(f) = &program.items[0] else {
            panic!("expected function");
        };
        let tail = f.body.tail.as_ref().expect("tail");
        let ExprKind::FieldAccess { base, field } = &tail.kind else {
            panic!("expected field access");
        };
        assert_eq!(field, "0");
        assert!(matches!(&base.kind, ExprKind::FieldAccess { field, .. } if field == "1"));
    }

    #[test]
    fn mutable_self_receiver_is_recorded() {
        let (program, diagnostics) = parse(
            "struct C { n: Int } impl C { fn a(&mut self) -> () { } fn b(&self) -> () { } fn c(self) -> () { } }",
            "test.aic",
        );
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Impl(impl_def) = &program.items[1] else {
            panic!("expected impl");
        };
        let receivers = impl_def
            .methods
            .iter()
            .map(|method| method.params[0].mutable_receiver)
            .collect::<Vec<_>>();
        assert_eq!(receivers, [true, false, false]);
    }

    #[test]
    fn parses_block_expressions_and_if_without_else() {
        let src = "fn f(x: Int) -> Int { let a = { let b = x; b + 1 }; if a > 1 { g(); } let c = match a { 1 => { let d = 2; d } _ => 0 }; while a > 9 { a; } { a; } c }";
        let stmts = body_stmts(src);
        // let a, if (no `;`), let c, while (no `;`), block (no `;`).
        assert_eq!(stmts.len(), 5, "{stmts:#?}");
        let Stmt::Let { expr, .. } = &stmts[0] else {
            panic!("expected let");
        };
        let ExprKind::Block { block } = &expr.kind else {
            panic!("expected block expression, found {expr:?}");
        };
        assert_eq!(block.stmts.len(), 1);
        assert!(block.tail.is_some());
        let Stmt::Expr { expr, .. } = &stmts[1] else {
            panic!("expected if statement");
        };
        let ExprKind::If { else_block, .. } = &expr.kind else {
            panic!("expected if");
        };
        assert!(else_block.stmts.is_empty() && else_block.tail.is_none());
        assert_eq!(else_block.span.start, else_block.span.end);
        let Stmt::Let { expr, .. } = &stmts[2] else {
            panic!("expected let");
        };
        let ExprKind::Match { arms, .. } = &expr.kind else {
            panic!("expected match");
        };
        // The comma after a block arm is optional.
        assert_eq!(arms.len(), 2);
        assert!(matches!(arms[0].body.kind, ExprKind::Block { .. }));
        assert!(
            matches!(&stmts[3], Stmt::Expr { expr, .. } if matches!(expr.kind, ExprKind::While { .. }))
        );
        assert!(
            matches!(&stmts[4], Stmt::Expr { expr, .. } if matches!(expr.kind, ExprKind::Block { .. }))
        );
    }

    #[test]
    fn non_block_expressions_still_need_semicolons() {
        let (_, diagnostics) = parse("fn f() -> Int { g() h() }", "test.aic");
        assert!(!diagnostics.is_empty());
        // A match arm whose body is not a block still needs its comma.
        let (_, diagnostics) = parse(
            "fn f(x: Int) -> Int { match x { 1 => 2 _ => 3 } }",
            "test.aic",
        );
        assert!(!diagnostics.is_empty());
    }

    #[test]
    fn parses_qualified_variant_patterns_and_values() {
        let src = "fn f(c: Color) -> Int { let d = Color::Red; match c { Color::Red => 1, Color::Blue(n) => n, Green => 2, other => 3 } }";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(f) = &program.items[0] else {
            panic!("expected function");
        };
        let Stmt::Let { expr, .. } = &f.body.stmts[0] else {
            panic!("expected let");
        };
        assert!(matches!(&expr.kind, ExprKind::Var(name) if name == "Color::Red"));
        let ExprKind::Match { arms, .. } = &f.body.tail.as_ref().expect("tail").kind else {
            panic!("expected match");
        };
        let kinds = arms
            .iter()
            .map(|arm| match &arm.pattern.kind {
                PatternKind::Variant { name, args } => format!("variant {name}/{}", args.len()),
                PatternKind::Var(name) => format!("binding {name}"),
                other => format!("{other:?}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            kinds,
            [
                "variant Color::Red/0",
                "variant Color::Blue/1",
                "variant Green/0",
                "binding other"
            ]
        );
    }

    #[test]
    fn desugars_if_let_while_let_and_let_else() {
        let stmts = body_stmts(
            "fn f(o: Option[Int]) -> Int { if let Some(x) = o { g(x); } while let Some(y) = o { break; } let Some(z) = o else { return 0; }; let (a, Some(b)) = (1, o) else { return 1; }; z }",
        );
        // if let -> match with the hidden else arm.
        let Stmt::Expr { expr, .. } = &stmts[0] else {
            panic!("expected if let statement");
        };
        let ExprKind::Match { arms, .. } = &expr.kind else {
            panic!("expected match, found {expr:?}");
        };
        assert!(
            matches!(&arms[1].pattern.kind, PatternKind::Var(name) if name == crate::ast::IF_LET_ELSE_BINDING)
        );
        // while let -> loop { match .. { .., _$while_let_end => break } }.
        let Stmt::Expr { expr, .. } = &stmts[1] else {
            panic!("expected while let statement");
        };
        let ExprKind::Loop { body, .. } = &expr.kind else {
            panic!("expected loop");
        };
        let ExprKind::Match { arms, .. } = &body.tail.as_ref().expect("tail").kind else {
            panic!("expected match in loop");
        };
        assert!(matches!(
            arms[1].body.kind,
            ExprKind::Break { expr: None, .. }
        ));
        // let-else with one binding -> `let z = match ..`.
        assert!(matches!(&stmts[2], Stmt::Let { name, .. } if name == "z"));
        // let-else with two bindings -> temporary plus projections.
        assert!(
            matches!(&stmts[3], Stmt::Let { name, .. } if name.starts_with(crate::ast::LET_ELSE_TMP_PREFIX))
        );
        assert!(matches!(&stmts[4], Stmt::Let { name, .. } if name == "a"));
        assert!(matches!(&stmts[5], Stmt::Let { name, .. } if name == "b"));
    }

    #[test]
    fn destructures_structs_in_let_and_rejects_refutable_patterns() {
        let stmts = body_stmts("fn f(p: P) -> Int { let P { x, y: (a, _), .. } = p; x }");
        let names = stmts
            .iter()
            .map(|stmt| match stmt {
                Stmt::Let { name, .. } => name.clone(),
                other => panic!("expected let, found {other:?}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(names[0], "__struct_let_0__P");
        assert_eq!(&names[1..], ["x", "a"]);
        for src in [
            "fn f(o: Option[Int]) -> Int { let (Some(1), x) = o; x }",
            "fn f(t: (Int, Int)) -> Int { let (1, y) = t; y }",
        ] {
            let (_, diagnostics) = parse(src, "test.aic");
            assert!(
                diagnostics.iter().any(|d| d.code == "E1110"),
                "{src}: {diagnostics:#?}"
            );
            assert_eq!(diagnostics.len(), 1, "{src}: {diagnostics:#?}");
        }
    }

    #[test]
    fn a_let_with_a_tuple_struct_is_a_match_with_one_arm() {
        let stmts = body_stmts(
            "fn f(p: P) -> Int { let Meters(x) = p; let Two(a, P { b, .. }): Two = p; let Meters(_) = p; a }",
        );
        let shown: Vec<_> = stmts
            .iter()
            .map(|stmt| match stmt {
                Stmt::Let {
                    name, expr, span, ..
                } => {
                    let is_match = crate::ast::let_match_pattern(expr).is_some();
                    let is_part = crate::ast::is_part_of_let_match(expr);
                    assert!(!is_match || expr.span == *span, "{expr:?}");
                    let kind = if is_match { "match" } else { "part" };
                    assert!(is_match != is_part, "{expr:?}");
                    format!("{kind} {name}")
                }
                Stmt::Expr { expr, .. } => {
                    assert!(crate::ast::let_match_pattern(expr).is_some());
                    "no name".to_string()
                }
                other => panic!("expected let, found {other:?}"),
            })
            .collect();
        let whole = format!("match {}0", crate::ast::LET_ELSE_TMP_PREFIX);
        assert_eq!(shown[0], "match x");
        assert_eq!(shown[1][..whole.len() - 1], whole[..whole.len() - 1]);
        assert_eq!(shown[2..], ["part a", "part b", "no name"]);
        // The checker knows whether the pattern matches every value.
        let (_, diagnostics) = parse(
            "fn f(o: Option[Int]) -> Int { let Some(x) = o; x }",
            "test.aic",
        );
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        // An arm that a program writes is never such a `let`.
        let stmts = body_stmts("fn f(p: P) -> Int { let x = match p { Meters(x) => x }; x }");
        let Stmt::Let { expr, .. } = &stmts[0] else {
            panic!("expected let");
        };
        assert!(crate::ast::let_match_pattern(expr).is_none());
    }

    #[test]
    fn newtype_is_a_name_except_before_a_name() {
        use crate::ast::Visibility;
        let src = "pub newtype Id[T: Show] = pub(crate) Vec[T];\nnewtype newtype = Int;\n\
                   fn newtype(newtype: Int) -> Int { newtype }";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let [Item::Struct(id), Item::Struct(second), Item::Function(function)] =
            program.items.as_slice()
        else {
            panic!("{:?}", program.items);
        };
        assert_eq!(id.shape, StructShape::Newtype);
        assert_eq!(
            (id.name.as_str(), id.visibility),
            ("Id", Visibility::Public)
        );
        assert_eq!(id.generics.len(), 1);
        assert_eq!(id.fields[0].name, "0");
        assert_eq!(id.fields[0].visibility, Visibility::Crate);
        assert_eq!(second.fields[0].visibility, Visibility::Private);
        assert_eq!(
            (second.name.as_str(), function.name.as_str()),
            ("newtype", "newtype")
        );
        for (code, src) in [
            ("E1076", "newtype Id;"),
            ("E1076", "newtype Id(Int);"),
            ("E1077", "newtype Id = Int fn f() -> Int { 1 }"),
        ] {
            let (_, diagnostics) = parse(src, "test.aic");
            let codes: Vec<_> = diagnostics.iter().map(|it| it.code.as_str()).collect();
            assert_eq!(codes, [code], "{src}: {diagnostics:#?}");
        }
    }

    #[test]
    fn a_type_with_a_condition_is_a_type_of_its_own() {
        let src = "type Port = Int where 1 <= self && self <= 9;\n\
                   pub newtype Id = pub Int where self > 0;\ntype Count = Int;";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let [Item::Struct(port), Item::Struct(id), Item::Function(alias)] =
            program.items.as_slice()
        else {
            panic!("{:?}", program.items);
        };
        assert_eq!(port.shape, StructShape::Refined);
        assert!(port.invariant.is_some());
        assert_eq!(port.fields[0].name, "0");
        assert_eq!(id.shape, StructShape::Newtype);
        assert!(id.invariant.is_some());
        assert!(crate::ast::decode_internal_type_alias(&alias.name).is_some());
        for (code, src) in [
            (
                "E1077",
                "type Port = Int where self > 0 fn f() -> Int { 1 }",
            ),
            (
                "E1077",
                "newtype Id = Int where self > 0 fn f() -> Int { 1 }",
            ),
            ("E1091", "pub type Port = Int where self > 0;"),
            ("E1358", "#[derive(Eq)] type Port = Int where self > 0;"),
            ("E2027", "#[must_end(end)] type Port = Int where self > 0;"),
        ] {
            let (_, diagnostics) = parse(src, "test.aic");
            let codes: Vec<_> = diagnostics.iter().map(|it| it.code.as_str()).collect();
            assert_eq!(codes, [code], "{src}: {diagnostics:#?}");
        }
    }

    #[test]
    fn a_name_that_is_declared_or_bound_twice_is_refused() {
        for (code, src) in [
            ("E1111", "fn f[T, T](a: T) -> T { a }"),
            ("E1111", "fn f[A, B, A](a: A, b: B) -> A { a }"),
            ("E1111", "struct S[T, T] { a: T }"),
            ("E1111", "enum E[T, T] { A(T), B }"),
            ("E1111", "trait Show[T, T] { fn show(a: T) -> Int; }"),
            (
                "E1111",
                "trait Show { fn show[T, T](self: Self, a: T) -> Int; }",
            ),
            ("E1111", "type Pair[T, T] = Vec[T];"),
            ("E1111", "fn f(a: Int, a: Int) -> Int { a }"),
            (
                "E1111",
                "struct S { a: Int }\nimpl S { fn m(self, self: Int) -> Int { 1 } }",
            ),
            ("E1111", "fn f() -> Int { let g = |a: Int, a: Int| a; 1 }"),
            ("E1252", "fn f(t: (Int, Int)) -> Int { let (a, a) = t; a }"),
            ("E1252", "fn f(p: P) -> Int { let P { x: a, y: a } = p; a }"),
            (
                "E1252",
                "fn f(t: (Int, Int)) -> Int { let a @ (a, b) = t; b }",
            ),
            (
                "E1245",
                "fn f(p: P) -> Int { let P { x: a, x: b, .. } = p; a }",
            ),
        ] {
            let (_, diagnostics) = parse(src, "test.aic");
            let codes: Vec<_> = diagnostics.iter().map(|d| d.code.as_str()).collect();
            assert_eq!(codes, [code], "{src}: {diagnostics:#?}");
        }
        for src in [
            "fn f(t: (Int, Int)) -> Int { let (a, _) = t; let (_, a) = t; a }",
            "fn f[T](a: T) -> T { a }\nfn g[T](a: T) -> T { let h = |a: T| a; h(a) }",
            "fn f(t: (Int, (Int, Int))) -> Int { let (a, (b, _)) = t; a + b }",
        ] {
            let (_, diagnostics) = parse(src, "test.aic");
            assert!(diagnostics.is_empty(), "{src}: {diagnostics:#?}");
        }
    }

    #[test]
    fn parses_multi_field_and_struct_like_variants() {
        let src = "enum Shape[T] { Rect(Int, T), Move { x: Int, y: T }, Empty } fn f(s: Shape[Int]) -> Int { match s { Rect(w, h) => w, Shape::Move { x, .. } => x, Empty => 0 } }";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Enum(shape) = &program.items[0] else {
            panic!("expected enum");
        };
        let payloads = shape
            .variants
            .iter()
            .map(|variant| match &variant.payload {
                Some(ty) => match &ty.kind {
                    TypeKind::Named { name, args } => format!("{name}/{}", args.len()),
                    other => format!("{other:?}"),
                },
                None => "none".to_string(),
            })
            .collect::<Vec<_>>();
        assert_eq!(payloads, ["Tuple/2", "Shape__Move/1", "none"]);
        // The payload struct follows the enum, generic over its parameters.
        let Item::Struct(payload) = &program.items[1] else {
            panic!("expected the payload struct");
        };
        assert_eq!(payload.name, "Shape__Move");
        assert_eq!(payload.generics.len(), 1);
        assert_eq!(payload.fields.len(), 2);
        // `Rect(w, h)` matches the tuple payload.
        let Item::Function(f) = &program.items[2] else {
            panic!("expected function");
        };
        let ExprKind::Match { arms, .. } = &f.body.tail.as_ref().expect("tail").kind else {
            panic!("expected match");
        };
        let PatternKind::Variant { args, .. } = &arms[0].pattern.kind else {
            panic!("expected variant pattern");
        };
        assert!(
            matches!(&args[..], [p] if matches!(&p.kind, PatternKind::Variant { name, args } if name == "Tuple" && args.len() == 2))
        );
        assert!(
            matches!(&arms[1].pattern.kind, PatternKind::Struct { name, .. } if name == "Shape::Move")
        );
    }

    #[test]
    fn parses_index_expressions_and_list_literals() {
        let (program, diagnostics) = parse(
            "fn f(v: Vec[Vec[Int]]) -> Int { let w = [1, 2, 3]; let e = []; v[0][1] }",
            "test.aic",
        );
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(f) = &program.items[0] else {
            panic!("expected function");
        };
        let callee_name = |expr: &Expr| match &expr.kind {
            ExprKind::Call { callee, args, .. } => match &callee.kind {
                ExprKind::Var(name) => (name.clone(), args.len()),
                other => panic!("unexpected callee {other:?}"),
            },
            other => panic!("expected call, found {other:?}"),
        };
        let Stmt::Let { expr, .. } = &f.body.stmts[0] else {
            panic!("expected let");
        };
        assert_eq!(
            callee_name(expr),
            (crate::ast::VEC_LITERAL_BUILTIN.to_string(), 3)
        );
        let Stmt::Let { expr, .. } = &f.body.stmts[1] else {
            panic!("expected let");
        };
        assert_eq!(
            callee_name(expr),
            (crate::ast::VEC_LITERAL_BUILTIN.to_string(), 0)
        );
        let tail = f.body.tail.as_ref().expect("tail");
        assert_eq!(
            callee_name(tail),
            (crate::ast::INDEX_BUILTIN.to_string(), 2)
        );
        let ExprKind::Call { args, .. } = &tail.kind else {
            panic!("expected call");
        };
        assert_eq!(
            callee_name(&args[0]),
            (crate::ast::INDEX_BUILTIN.to_string(), 2)
        );
    }

    #[test]
    fn parses_casts_between_unary_and_binary_operators() {
        let (program, diagnostics) = parse(
            "fn f(x: Int32, as: Int) -> Int64 { let a = -x as Int64; let b = as * x as Int; a }",
            "test.aic",
        );
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(f) = &program.items[0] else {
            panic!("expected function");
        };
        let cast_of = |expr: &Expr| match &expr.kind {
            ExprKind::Call { callee, args, .. } => match &callee.kind {
                ExprKind::Var(name) => (name.clone(), args[0].clone()),
                other => panic!("unexpected callee {other:?}"),
            },
            other => panic!("expected cast call, found {other:?}"),
        };
        // `-x as Int64` is `(-x) as Int64`.
        let Stmt::Let { expr, .. } = &f.body.stmts[0] else {
            panic!("expected let");
        };
        let (callee, operand) = cast_of(expr);
        assert_eq!(callee, format!("{}Int64", crate::ast::CAST_BUILTIN_PREFIX));
        assert!(
            matches!(operand.kind, ExprKind::Unary { .. }),
            "{operand:?}"
        );
        // `as * x as Int` is `as * (x as Int)`; `as` is still an identifier.
        let Stmt::Let { expr, .. } = &f.body.stmts[1] else {
            panic!("expected let");
        };
        let ExprKind::Binary { lhs, rhs, .. } = &expr.kind else {
            panic!("expected binary, found {expr:?}");
        };
        assert!(matches!(&lhs.kind, ExprKind::Var(name) if name == "as"));
        assert_eq!(
            cast_of(rhs).0,
            format!("{}Int", crate::ast::CAST_BUILTIN_PREFIX)
        );

        let (_, diagnostics) = parse("fn f(x: Int) -> Int { x as }", "test.aic");
        assert!(!diagnostics.is_empty(), "a cast needs a target type");
    }

    #[test]
    fn parses_simple_function() {
        let src = r#"
module demo.main;

fn add(x: Int, y: Int) -> Int {
    x + y
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty());
        let program = program.expect("program");
        assert_eq!(program.items.len(), 1);
        match &program.items[0] {
            Item::Function(f) => {
                assert_eq!(f.name, "add");
                assert_eq!(f.params.len(), 2);
            }
            _ => panic!("expected function"),
        }
    }

    #[test]
    fn parses_match_expression() {
        let src = r#"
fn f(x: Option[Int]) -> Int {
    match x {
        None => 0,
        Some(v) => v,
    }
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty());
        let program = program.expect("program");
        let f = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!(),
        };
        let tail = f.body.tail.as_ref().expect("tail");
        assert!(matches!(tail.kind, ExprKind::Match { .. }));
    }

    /// The number of arms of the `match` in a function with this text, without an error.
    fn arms_of(arms: &str) -> usize {
        let source = format!("fn f(p: P, b: Bool) -> Int {{ match p {{ {arms} }} }}");
        let (program, diagnostics) = parse(&source, "test.aic");
        assert!(diagnostics.is_empty(), "{arms}: {diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(function) = &program.items[0] else {
            panic!("{arms}");
        };
        match &function.body.tail.as_ref().expect("tail").kind {
            ExprKind::Match { arms, .. } => arms.len(),
            _ => panic!("{arms}"),
        }
    }

    #[test]
    fn an_arm_with_a_block_needs_no_comma_before_any_pattern() {
        for next in [
            "(true, true)",
            "(a, _) if a",
            "(1 | 2) | 3",
            "-1",
            "-1.5",
            "-5..=-3",
            "-5.. if b",
            "..=3",
            "..=-3 | 7 if b",
            "-1 if |c, d| c",
            "-5.. | 7 if b && |c: Fn(Int, Int) -> Int, d| c(d, d)",
            "(1) | _ | 3 if |c, d| c",
            "-1 if continue 'a | b || break 'a |c, d| c",
        ] {
            for body in [
                "{ 1 }",
                "if b { 1 } else { 2 }",
                "match b { _ => { 1 } }",
                "loop { break 1; }",
                "'a: while b { }",
                "unsafe { 1 }",
            ] {
                let arms = format!("0 => {body} {next} => {{ 2 }} {next} => 3, _ => 4");
                assert_eq!(arms_of(&arms), 4, "{arms}");
            }
        }
    }

    #[test]
    fn a_block_in_an_arm_can_be_the_start_of_a_longer_expression() {
        for body in [
            "{ g }(1)",
            "{ g }(1)(2) - 3",
            "{ 1 } - 2",
            "{ 1 } - if b { 1 } else { 2 }",
            "{ 1 } - 2 | if b { 1 } else { 2 }",
            "{ 1 } - x + if b { 1 } else { 2 }",
            "{ 1 } - !if b { 1 } else { 2 }",
            "{ g }(1) * if b { 1 } else { 2 }",
            "{ 1 } - match b { _ => 1 }",
            "{ 1 } - 5..if b { 1 } else { 2 }",
            "{ 1 } - x | y",
            "{ g }(|a, b| a, |a| a)(2)",
            "{ 1 } ..= if b { 1 } else { 2 }",
            "{ v }[0]",
            "{ v }.len()",
        ] {
            assert_eq!(arms_of(&format!("0 => {body}, _ => {body}")), 2, "{body}");
        }
        // Without a block the comma is needed.
        let source = "fn f(p: P) -> Int { match p { 0 => g (1, 2) => 2, _ => 3 } }";
        assert_eq!(parse(source, "test.aic").1[0].code, "E1045");
    }

    #[test]
    fn parses_match_or_pattern_and_guard() {
        let src = r#"
fn f(x: Option[Int], ready: Bool) -> Int {
    match x {
        None | Some(v) if ready => 1,
        _ => 0,
    }
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let f = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!(),
        };
        let tail = f.body.tail.as_ref().expect("tail");
        let ExprKind::Match { arms, .. } = &tail.kind else {
            panic!("expected match expression");
        };
        assert_eq!(arms.len(), 2);
        assert!(arms[0].guard.is_some());
        assert!(matches!(arms[0].pattern.kind, PatternKind::Or { .. }));
    }

    #[test]
    fn parses_extended_match_patterns() {
        let src = r#"
struct User {
    name: String,
    age: Int,
}

fn f(method: String, c: Char, u: User) -> Int {
    let m = match method {
        "GET" => 1,
        "POST" => 2,
        _ => 0,
    };
    let n = match c {
        'a' => 10,
        _ => 20,
    };
    match u {
        User { name, age: years, .. } => m + n + years,
    }
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let f = match &program.items[1] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };

        let first_match = match &f.body.stmts[0] {
            Stmt::Let { expr, .. } => expr,
            _ => panic!("expected first let"),
        };
        let ExprKind::Match { arms, .. } = &first_match.kind else {
            panic!("expected match expression for first let");
        };
        assert!(matches!(arms[0].pattern.kind, PatternKind::String(ref v) if v == "GET"));

        let second_match = match &f.body.stmts[1] {
            Stmt::Let { expr, .. } => expr,
            _ => panic!("expected second let"),
        };
        let ExprKind::Match { arms, .. } = &second_match.kind else {
            panic!("expected match expression for second let");
        };
        assert!(matches!(arms[0].pattern.kind, PatternKind::Char('a')));

        let tail = f.body.tail.as_ref().expect("tail expression");
        let ExprKind::Match { arms, .. } = &tail.kind else {
            panic!("expected tail match expression");
        };
        let PatternKind::Struct {
            name,
            fields,
            has_rest,
        } = &arms[0].pattern.kind
        else {
            panic!("expected struct pattern");
        };
        assert_eq!(name, "User");
        assert!(*has_rest);
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].name, "name");
        assert!(matches!(fields[0].pattern.kind, PatternKind::Var(ref v) if v == "name"));
        assert_eq!(fields[1].name, "age");
        assert!(matches!(fields[1].pattern.kind, PatternKind::Var(ref v) if v == "years"));
    }

    use crate::ast::{
        RangeBound, StructShape, RANGE_BUILTIN, RANGE_FROM_BUILTIN, RANGE_FULL_BUILTIN,
        RANGE_TO_BUILTIN, RANGE_TO_INCLUSIVE_BUILTIN,
    };

    #[test]
    fn parses_tuple_and_unit_structs() {
        let src = "struct Meters(Int);\npub struct Pair[T](T, pub T) invariant 0 == 0;\nstruct Origin;\nstruct Named { x: Int }";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let shapes: Vec<(String, StructShape, Vec<String>)> = program
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Struct(s) => Some((
                    s.name.clone(),
                    s.shape,
                    s.fields.iter().map(|f| f.name.clone()).collect(),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(
            shapes,
            vec![
                (
                    "Meters".to_string(),
                    StructShape::Tuple,
                    vec!["0".to_string()]
                ),
                (
                    "Pair".to_string(),
                    StructShape::Tuple,
                    vec!["0".to_string(), "1".to_string()]
                ),
                ("Origin".to_string(), StructShape::Unit, Vec::new()),
                (
                    "Named".to_string(),
                    StructShape::Named,
                    vec!["x".to_string()]
                ),
            ]
        );
        for bad in ["struct S();", "struct S(Int)", "struct S"] {
            let (_, diagnostics) = parse(bad, "test.aic");
            assert!(!diagnostics.is_empty(), "{bad} should not parse");
        }
    }

    #[test]
    fn parses_explicit_type_arguments_on_calls() {
        let src = "fn f() -> Int { let a = make::[Int](); let b = pair::[Int, Vec[Bool]](1, v); let c = x.m::[Int](2); let d = Box::Full::[Int](3); 0 }";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(f) = &program.items[0] else {
            panic!("expected function");
        };
        let call = |idx: usize| match &f.body.stmts[idx] {
            Stmt::Let { expr, .. } => match &expr.kind {
                ExprKind::Call {
                    callee, type_args, ..
                } => (
                    match &callee.kind {
                        ExprKind::Var(name) => name.clone(),
                        ExprKind::FieldAccess { field, .. } => format!(".{field}"),
                        other => panic!("unexpected callee {other:?}"),
                    },
                    type_args.len(),
                ),
                other => panic!("expected call, found {other:?}"),
            },
            other => panic!("expected let, found {other:?}"),
        };
        assert_eq!(call(0), ("make".to_string(), 1));
        assert_eq!(call(1), ("pair".to_string(), 2));
        assert_eq!(call(2), (".m".to_string(), 1));
        assert_eq!(call(3), ("Box::Full".to_string(), 1));

        for bad in [
            "fn f() -> Int { make::[Int] }",
            "fn f() -> Int { make::[]() }",
        ] {
            let (_, diagnostics) = parse(bad, "test.aic");
            assert!(
                diagnostics.iter().any(|d| d.code == "E1312"),
                "{bad}: {diagnostics:#?}"
            );
        }
    }

    #[test]
    fn parses_closures_with_and_without_return_annotations() {
        let src = "fn f() -> Int { let a = |x: Int| -> Int { x }; let b = |x| { x }; let c = |x, y| x + y; let d = || 1; 0 }";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(f) = &program.items[0] else {
            panic!("expected function");
        };
        let closure = |idx: usize| match &f.body.stmts[idx] {
            Stmt::Let { expr, .. } => match &expr.kind {
                ExprKind::Closure {
                    params,
                    ret_type,
                    body,
                } => (
                    params.len(),
                    ret_type.is_some(),
                    body.stmts.len(),
                    body.tail.is_some(),
                ),
                other => panic!("expected closure, found {other:?}"),
            },
            other => panic!("expected let, found {other:?}"),
        };
        assert_eq!(closure(0), (1, true, 0, true));
        assert_eq!(closure(1), (1, false, 0, true));
        assert_eq!(closure(2), (2, false, 0, true));
        assert_eq!(closure(3), (0, false, 0, true));

        let (_, diagnostics) = parse("fn f() -> Int { let a = |x: Int| -> Int x; 0 }", "test.aic");
        assert!(
            diagnostics.iter().any(|d| d.code == "E1074"),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn literals_above_int64_max_keep_their_exact_value() {
        // #516: expression literals hold their exact magnitude; patterns and
        // range bounds hold their exact signed value, `-` included.
        let src = "fn f(n: UInt64, m: Int, w: UInt128) -> Int {\n\
                   let a = 18446744073709551615;\n\
                   let b = -9223372036854775808;\n\
                   match n { 18446744073709551615 => 1, 9223372036854775808..=18446744073709551614 => 2, _ => 0 }\n\
                   + match m { -9223372036854775808 => 1, _ => 0 }\n\
                   + match w { 340282366920938463463374607431768211455 => 1, _ => 0 }\n\
                   }";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(f) = &program.items[0] else {
            panic!("expected function");
        };
        let Stmt::Let { expr: a, .. } = &f.body.stmts[0] else {
            panic!("expected let");
        };
        assert!(matches!(a.kind, ExprKind::Int(v, None) if v == u128::from(u64::MAX)));
        let Stmt::Let { expr: b, .. } = &f.body.stmts[1] else {
            panic!("expected let");
        };
        let ExprKind::Unary {
            op: crate::ast::UnaryOp::Neg,
            expr: inner,
        } = &b.kind
        else {
            panic!("expected negation, got {:?}", b.kind);
        };
        assert!(matches!(inner.kind, ExprKind::Int(v, None) if v == 1u128 << 63));

        let mut patterns = Vec::new();
        fn collect(expr: &Expr, out: &mut Vec<PatternKind>) {
            match &expr.kind {
                ExprKind::Match { arms, .. } => {
                    out.extend(arms.iter().map(|arm| arm.pattern.kind.clone()))
                }
                ExprKind::Binary { lhs, rhs, .. } => {
                    collect(lhs, out);
                    collect(rhs, out);
                }
                _ => {}
            }
        }
        collect(f.body.tail.as_deref().expect("tail"), &mut patterns);
        let u64_max = crate::ast::IntPatternValue::new(false, u128::from(u64::MAX));
        assert!(matches!(&patterns[0], PatternKind::Int(v, None) if *v == u64_max));
        assert!(matches!(
            &patterns[1],
            PatternKind::Range { start: Some(RangeBound::Int(lo)), end: Some(RangeBound::Int(hi)), inclusive: true }
                if *lo == crate::ast::IntPatternValue::new(false, 1u128 << 63)
                    && *hi == crate::ast::IntPatternValue::new(false, u128::from(u64::MAX) - 1)
        ));
        assert!(matches!(
            &patterns[3],
            PatternKind::Int(v, None) if v.is_negative() && v.magnitude() == 1u128 << 63
                && v.to_i128() == Some(i128::from(i64::MIN))
        ));
        assert!(matches!(
            &patterns[5],
            PatternKind::Int(v, None) if *v == crate::ast::IntPatternValue::new(false, u128::MAX)
                && v.to_i128().is_none()
        ));
    }

    #[test]
    fn attribute_integer_arguments_must_fit_int() {
        let (_, diagnostics) = parse(
            "#[limit(order = -9223372036854775808)] struct A {}",
            "test.aic",
        );
        let codes = diagnostics.iter().map(|diag| diag.code.as_str());
        assert_eq!(codes.collect::<Vec<_>>(), ["E1376"], "{diagnostics:#?}");
        for src in [
            "#[limit(order = 9223372036854775808)] struct A {}",
            "#[limit(order = -9223372036854775809)] struct A {}",
        ] {
            let (_, diagnostics) = parse(src, "test.aic");
            assert!(
                diagnostics.iter().any(|d| d.code == "E0004"
                    && d.message.contains("out of range for an attribute argument")),
                "{src}: {diagnostics:#?}"
            );
        }
    }

    #[test]
    fn parses_range_float_negative_and_binding_patterns() {
        let src = "fn f(n: Int) -> Int { match n { -5..=-1 => 1, 0..10 => 2, 100.. => 3, ..=-6 => 4, x @ 10..=99 => x, -7 => 5, _ => 0 } }";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(f) = &program.items[0] else {
            panic!("expected function");
        };
        let tail = f.body.tail.as_deref().expect("match");
        let ExprKind::Match { arms, .. } = &tail.kind else {
            panic!("expected match");
        };
        let kinds: Vec<&PatternKind> = arms.iter().map(|arm| &arm.pattern.kind).collect();
        let int_bound = |value: i64| {
            Some(RangeBound::Int(crate::ast::IntPatternValue::from_i64(
                value,
            )))
        };
        assert!(matches!(
            kinds[0],
            PatternKind::Range { start, end, inclusive: true }
                if *start == int_bound(-5) && *end == int_bound(-1)
        ));
        assert!(matches!(
            kinds[1],
            PatternKind::Range { start, end, inclusive: false }
                if *start == int_bound(0) && *end == int_bound(10)
        ));
        assert!(matches!(
            kinds[2],
            PatternKind::Range { start, end: None, .. } if *start == int_bound(100)
        ));
        assert!(matches!(
            kinds[3],
            PatternKind::Range { start: None, end, inclusive: true } if *end == int_bound(-6)
        ));
        assert!(
            matches!(kinds[4], PatternKind::Binding { name, pattern } if name == "x" && matches!(pattern.kind, PatternKind::Range { .. }))
        );
        assert!(
            matches!(kinds[5], PatternKind::Int(v, _) if *v == crate::ast::IntPatternValue::from_i64(-7))
        );

        let (program, diagnostics) = parse(
            "fn g(c: Char, x: Float64) -> Int { match c { 'a'..='z' => 1, _ => 0 } + match x { -0.5 => 1, 2.5 => 2, _ => 0 } }",
            "test.aic",
        );
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        assert!(program.is_some());

        for bad in [
            "fn f(n: Int) -> Int { match n { ..5 => 1, _ => 0 } }",
            "fn f(n: Int) -> Int { match n { 1..= => 1, _ => 0 } }",
            "fn f(n: Int) -> Int { match n { 1..='z' => 1, _ => 0 } }",
            "fn f(n: Int) -> Int { match n { 1.5..2.5 => 1, _ => 0 } }",
        ] {
            let (_, diagnostics) = parse(bad, "test.aic");
            assert!(
                diagnostics.iter().any(|d| d.code == "E1310"),
                "{bad}: {diagnostics:#?}"
            );
        }
    }

    #[test]
    fn parses_range_expressions_with_lowest_precedence() {
        let src = "fn f(a: Int, v: Vec[Int]) -> Int { let r = a + 1..a * 2; let s = v[2..]; let t = v[..=3]; let u = v[..]; let w = ..a; for i in 0..=a { }; 0 }";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(f) = &program.items[0] else {
            panic!("expected function");
        };
        let callee = |stmt: &Stmt| match stmt {
            Stmt::Let { expr, .. } => match &expr.kind {
                ExprKind::Call { callee, args, .. } => match &callee.kind {
                    ExprKind::Var(name) => (name.clone(), args.clone()),
                    other => panic!("unexpected callee {other:?}"),
                },
                other => panic!("expected call, found {other:?}"),
            },
            other => panic!("expected let, found {other:?}"),
        };
        let (name, args) = callee(&f.body.stmts[0]);
        assert_eq!(name, RANGE_BUILTIN);
        assert!(matches!(
            args[0].kind,
            ExprKind::Binary { op: BinOp::Add, .. }
        ));
        assert!(matches!(
            args[1].kind,
            ExprKind::Binary { op: BinOp::Mul, .. }
        ));
        let index_arg = |stmt: &Stmt| {
            let (_, args) = callee(stmt);
            match &args[1].kind {
                ExprKind::Call { callee, args, .. } => match &callee.kind {
                    ExprKind::Var(name) => (name.clone(), args.len()),
                    other => panic!("unexpected callee {other:?}"),
                },
                other => panic!("expected range, found {other:?}"),
            }
        };
        assert_eq!(
            index_arg(&f.body.stmts[1]),
            (RANGE_FROM_BUILTIN.to_string(), 1)
        );
        assert_eq!(
            index_arg(&f.body.stmts[2]),
            (RANGE_TO_INCLUSIVE_BUILTIN.to_string(), 1)
        );
        assert_eq!(
            index_arg(&f.body.stmts[3]),
            (RANGE_FULL_BUILTIN.to_string(), 0)
        );
        assert_eq!(callee(&f.body.stmts[4]).0, RANGE_TO_BUILTIN);
        // `for i in 0..=a` counts directly, with a `done` flag instead of `a + 1`.
        let Stmt::Expr { expr, .. } = &f.body.stmts[5] else {
            panic!("expected for statement");
        };
        let ExprKind::If { then_block, .. } = &expr.kind else {
            panic!("expected desugared for");
        };
        assert_eq!(then_block.stmts.len(), 3, "start, end and done bindings");

        let (_, diagnostics) = parse("fn f() -> Int { let r = 1..=; 0 }", "test.aic");
        assert!(
            diagnostics.iter().any(|d| d.code == "E1310"),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn parses_loop_labels_on_while_loop_and_for() {
        let src = "fn f() -> Int { 'a: while true { continue 'a; } 'b: for i in 0..3 { break 'b; } 'c: loop { break 'c 1; } }";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(f) = &program.items[0] else {
            panic!("expected function");
        };
        let Stmt::Expr { expr, .. } = &f.body.stmts[0] else {
            panic!("expected while statement");
        };
        let ExprKind::While { label, body, .. } = &expr.kind else {
            panic!("expected while, found {expr:?}");
        };
        assert_eq!(label.as_deref(), Some("a"));
        let Some(Stmt::Expr { expr: cont, .. }) = body.stmts.first() else {
            panic!("expected continue");
        };
        assert!(matches!(&cont.kind, ExprKind::Continue { label: Some(l) } if l == "a"));
        // `for` desugars to `if true { ..; loop { .. } }`; the label is on the loop.
        let Stmt::Expr { expr, .. } = &f.body.stmts[1] else {
            panic!("expected for statement");
        };
        let ExprKind::If { then_block, .. } = &expr.kind else {
            panic!("expected desugared for, found {expr:?}");
        };
        let tail = then_block.tail.as_deref().expect("loop");
        assert!(matches!(&tail.kind, ExprKind::Loop { label: Some(l), .. } if l == "b"));
        let tail = f.body.tail.as_deref().expect("tail loop");
        let ExprKind::Loop { label, body } = &tail.kind else {
            panic!("expected loop");
        };
        assert_eq!(label.as_deref(), Some("c"));
        let Some(Stmt::Expr { expr: brk, .. }) = body.stmts.first() else {
            panic!("expected break");
        };
        assert!(matches!(&brk.kind, ExprKind::Break { label: Some(l), expr: Some(_) } if l == "c"));

        for bad in [
            "fn f() -> () { 'a: if true { } }",
            "fn f() -> () { 'a while true { } }",
        ] {
            let (_, diagnostics) = parse(bad, "test.aic");
            assert!(
                diagnostics.iter().any(|d| d.code == "E1306"),
                "{bad}: {diagnostics:#?}"
            );
        }
    }

    #[test]
    fn parses_while_loop_break_and_continue() {
        let src = r#"
fn f(mut_n: Int) -> Int {
    let mut n = mut_n;
    while n > 0 {
        if n == 2 {
            n = n - 1;
            continue;
        } else {
            ()
        };
        n = n - 1;
    };
    loop {
        break 42
    }
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let f = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        assert!(matches!(
            f.body.stmts[1],
            crate::ast::Stmt::Expr {
                expr: Expr {
                    kind: ExprKind::While { .. },
                    ..
                },
                ..
            }
        ));
        let tail = f.body.tail.as_ref().expect("tail expression");
        let ExprKind::Loop { body, .. } = &tail.kind else {
            panic!("expected loop tail");
        };
        assert!(matches!(
            body.tail,
            Some(ref expr)
                if matches!(expr.kind, ExprKind::Break { .. })
        ));
    }

    #[test]
    fn parses_for_in_vec_and_range_forms() {
        let src = r#"
import std.vec;

fn f(v: Vec[Int], n: Int) -> Int {
    let mut acc = 0;
    for item in v {
        acc = acc + item;
    };
    for i in 0..n {
        if i == 2 {
            continue;
        } else {
            ()
        };
        acc = acc + i;
    };
    for j in range(0, n) {
        if j == 3 {
            break;
        } else {
            ()
        };
        acc = acc + j;
    };
    acc
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let f = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        assert_eq!(f.body.stmts.len(), 4);
        for stmt in &f.body.stmts[1..] {
            assert!(matches!(
                stmt,
                Stmt::Expr {
                    expr: Expr {
                        kind: ExprKind::If { .. },
                        ..
                    },
                    ..
                }
            ));
        }
    }

    #[test]
    fn parses_intrinsic_function_declaration() {
        let src = r#"
    intrinsic fn aic_fs_exists_intrinsic(path: String) -> Bool effects { fs };
    "#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let intrinsic_fn = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        assert!(intrinsic_fn.is_intrinsic);
        assert_eq!(intrinsic_fn.intrinsic_abi.as_deref(), Some("runtime"));
        assert_eq!(intrinsic_fn.effects, vec!["fs".to_string()]);
        assert!(intrinsic_fn.body.stmts.is_empty());
        assert!(intrinsic_fn.body.tail.is_none());
    }

    #[test]
    fn parses_function_capabilities_clause() {
        let src = r#"
    fn run() -> Int effects { io, fs } capabilities { io, fs } {
        0
    }
    "#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let func = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        assert_eq!(func.effects, vec!["io".to_string(), "fs".to_string()]);
        assert_eq!(func.capabilities, vec!["io".to_string(), "fs".to_string()]);
    }

    #[test]
    fn reports_intrinsic_function_with_body() {
        let src = r#"
    intrinsic fn aic_bad_intrinsic() -> Int {
        1
    }
    "#;
        let (_program, diagnostics) = parse(src, "test.aic");
        assert!(
            diagnostics.iter().any(|d| d.code == "E1093"),
            "diags={diagnostics:#?}"
        );
    }

    #[test]
    fn reports_missing_arrow() {
        let src = "fn bad(x: Int) Int { x }";
        let (_program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.iter().any(|d| d.code == "E1006"));
    }

    #[test]
    fn recovers_multiple_statement_errors_in_single_block() {
        let src = r#"
fn bad() -> Int {
    let x = ;
    let y = ;
    return 1
    let z = 2;
}

fn ok() -> Int { 1 }
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(program.is_some(), "program should still be produced");
        assert!(
            diagnostics.len() >= 3,
            "expected multiple diagnostics, got {:#?}",
            diagnostics
        );
        assert!(diagnostics.iter().any(|d| d.code == "E1041"));
    }

    #[test]
    fn parses_async_function_and_await() {
        let src = r#"
async fn ping() -> Int {
    41
}

async fn main() -> Int {
    await ping() + 1
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        match &program.items[0] {
            Item::Function(f) => assert!(f.is_async),
            _ => panic!("expected function"),
        }
    }

    #[test]
    fn parses_closure_expression_and_fn_type() {
        let src = r#"
fn apply(f: Fn(Int) -> Int, x: Int) -> Int {
    f(x)
}

fn main() -> Int {
    let inc = |x: Int| -> Int { x + 1 };
    apply(inc, 41)
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let main_fn = match &program.items[1] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        let Stmt::Let { expr, .. } = &main_fn.body.stmts[0] else {
            panic!("expected let stmt");
        };
        assert!(matches!(expr.kind, ExprKind::Closure { .. }));
    }

    #[test]
    fn parses_zero_arg_closure_expression() {
        let src = r#"
fn apply(f: Fn() -> Int) -> Int {
    f()
}

fn main() -> Int {
    let one = || -> Int { 1 };
    apply(one)
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let main_fn = match &program.items[1] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        let Stmt::Let { expr, .. } = &main_fn.body.stmts[0] else {
            panic!("expected let stmt");
        };
        assert!(matches!(expr.kind, ExprKind::Closure { .. }));
    }

    #[test]
    fn parses_general_attributes_on_items_fields_params_and_variants() {
        let src = r#"
#[layout(order = 1)]
struct Users {
    #[note(short)]
    name: String,
}

enum Reply {
    #[status(code = 200)]
    Ok(String),
}

#[label("/:id")]
async fn show_user(
    #[from("id")] id: String,
    #[from("x-request-id")] request_id: String
) -> Int {
    0
}
"#;
        // No attribute here is known. The parser keeps them all the same.
        let (program, diagnostics) = parse(src, "test.aic");
        let codes = diagnostics.iter().map(|diag| diag.code.as_str());
        assert_eq!(codes.collect::<Vec<_>>(), ["E1376"; 6], "{diagnostics:#?}");
        let program = program.expect("program");

        let users = match &program.items[0] {
            Item::Struct(value) => value,
            other => panic!("expected struct, got {other:?}"),
        };
        assert_eq!(users.attrs.len(), 1);
        assert_eq!(users.attrs[0].name, "layout");
        assert_eq!(users.fields[0].attrs[0].name, "note");

        let reply = match &program.items[1] {
            Item::Enum(value) => value,
            other => panic!("expected enum, got {other:?}"),
        };
        assert_eq!(reply.variants[0].attrs[0].name, "status");

        let show_user = match &program.items[2] {
            Item::Function(value) => value,
            other => panic!("expected function, got {other:?}"),
        };
        assert_eq!(show_user.attrs[0].name, "label");
        assert_eq!(show_user.params[0].attrs[0].name, "from");
        assert_eq!(show_user.params[1].attrs[0].name, "from");
    }

    #[test]
    fn only_a_declaration_of_std_can_be_unstable() {
        let good = "module std.new;
            #[unstable] pub fn a() -> Int { 0 }
            #[unstable] pub async fn b() -> Int { 0 }
            #[unstable] intrinsic fn c() -> Int;
            #[unstable] pub struct D { n: Int }
            #[unstable] pub enum E { A }
            #[unstable] pub trait F[T] { #[unstable] fn f(self: T) -> Int; }
            #[unstable] const G: Int = 1;
            #[unstable] type H = Int;
            #[unstable] type I = Int where self > 0;
            #[unstable] newtype J = Int;
            impl D { #[unstable] pub fn d(self) -> Int { 0 } }";
        let (_, diagnostics) = parse(good, "new.aic");
        assert_eq!(diagnostics, []);

        let trait_impl = "trait T[A] { fn f(self: A) -> Int; } struct A { n: Int }";
        let cases = [
            ("#[unstable] fn a() -> Int { 0 }", "is only for `std`"),
            (
                "module app; #[unstable] fn a() -> Int { 0 }",
                "is only for `std`",
            ),
            (
                "module std.new; struct A { #[unstable] n: Int }",
                "is not supported on a struct field",
            ),
            (
                "module std.new; enum A { #[unstable] B }",
                "is not supported on an enum variant",
            ),
            (
                "module std.new; fn a(#[unstable] n: Int) -> Int { n }",
                "is not supported on a parameter",
            ),
            (
                "module std.new; #[unstable] effect db;",
                "is not supported on an effect",
            ),
            (
                "module std.new; struct A { n: Int } #[unstable] impl A { }",
                "is not supported on an impl block",
            ),
            (
                "module std.new; trait T[A] { #[unstable] type I; }",
                "is not supported on an associated type",
            ),
            (
                &format!("module std.new; {trait_impl} impl T[A] {{ #[unstable] fn f(self) -> Int {{ 0 }} }}"),
                "is not supported on a method in the `impl` of a trait",
            ),
            (
                "module std.new; #[unstable(since = 1)] fn a() -> Int { 0 }",
                "takes no arguments",
            ),
            (
                "module std.new; #[unstable] #[unstable] fn a() -> Int { 0 }",
                "is there twice",
            ),
        ];
        for (src, message) in cases {
            let (_, diagnostics) = parse(src, "new.aic");
            let [found] = &diagnostics[..] else {
                panic!("{src}: {diagnostics:#?}");
            };
            assert_eq!(found.code, "E1376", "{src}");
            assert_eq!(found.message, format!("`#[unstable]` {message}"), "{src}");
        }
    }

    /// The compiler knew these attributes before #553.
    #[test]
    fn attributes_of_a_web_framework_are_unknown() {
        let cases = [
            ("#[get(\"/a\")] fn a() -> Int { 0 }", "get"),
            ("#[post(\"/a\")] async fn a() -> Int { 0 }", "post"),
            ("#[put(\"/a\")] fn a() -> Int { 0 }", "put"),
            ("#[patch(\"/a\")] fn a() -> Int { 0 }", "patch"),
            ("#[delete(\"/a\")] fn a() -> Int { 0 }", "delete"),
            ("#[filter(order = 1)] struct A {}", "filter"),
            ("fn a(#[body] n: Int) -> Int { n }", "body"),
            ("fn a(#[header(\"n\")] n: Int) -> Int { n }", "header"),
            ("fn a(#[path(\"n\")] n: Int) -> Int { n }", "path"),
            ("fn a(#[query(\"n\")] n: Int) -> Int { n }", "query"),
            ("struct A { #[validate(min = 1)] n: Int }", "validate"),
        ];
        for (src, name) in cases {
            let (_, diagnostics) = parse(src, "test.aic");
            let [found] = &diagnostics[..] else {
                panic!("{src}: {diagnostics:#?}");
            };
            assert_eq!(found.code, "E1376", "{src}");
            assert_eq!(found.message, format!("unknown attribute `#[{name}]`"));
            let known = "the known attributes are `test`, `should_panic`, `property`, \
                         `allocation_limit`, `no_share`, `must_end`, `derive`, `name`, `no_alloc`, `no_copy`, `no_rc`, `no_panic`, `may_panic`";
            assert_eq!(found.help, [known], "{src}");
        }
    }

    #[test]
    fn a_wrong_allocation_limit_is_an_error() {
        let test = |attributes: &str| format!("#[test] {attributes} fn a() {{ }}");
        let number = "takes one number of bytes";
        let cases = [
            (test("#[allocation_limit]"), number),
            (test("#[allocation_limit()]"), number),
            (test("#[allocation_limit(5, 6)]"), number),
            (test("#[allocation_limit(bytes = 5)]"), number),
            (test("#[allocation_limit(\"5\")]"), number),
            (test("#[allocation_limit(true)]"), number),
            (test("#[allocation_limit(-1)]"), "cannot be below 0: `-1`"),
            (
                test("#[allocation_limit(LIMIT)]"),
                "a number, not a name: `LIMIT`",
            ),
            (
                test("#[allocation_limit(5)] #[allocation_limit(5)]"),
                "is there twice",
            ),
            (
                "#[allocation_limit(5)] fn a() -> () { }".to_string(),
                "on a function that is no test",
            ),
            (
                "#[property] #[allocation_limit(5)] fn a(n: Int) { }".to_string(),
                "on a `#[property]`",
            ),
            (
                "#[allocation_limit(5)] async fn a() -> () { }".to_string(),
                "is not supported on an `async` function",
            ),
            (
                "struct A { n: Int } impl A { #[allocation_limit(5)] fn f(self) -> () { } }"
                    .to_string(),
                "is not supported on a method",
            ),
            (
                "#[allocation_limit(5)] struct A { n: Int }".to_string(),
                "is not supported on a struct",
            ),
        ];
        for (src, message) in cases {
            let (_, diagnostics) = parse(&src, "test.aic");
            let [found] = &diagnostics[..] else {
                panic!("{src}: {diagnostics:#?}");
            };
            assert_eq!(found.code, "E1387", "{src}");
            assert!(found.message.contains(message), "{src}: {}", found.message);
            let is_for_tests = src.starts_with("#[test]") || src.starts_with("#[property]");
            let help = found.help.join(" ");
            assert_eq!(!help.contains("`#[no_alloc]`"), is_for_tests, "{src}");
        }

        let (_, diagnostics) = parse(&test("#[allocation_limit(9_223_372_036_854_775_808)]"), "");
        let codes: Vec<_> = diagnostics.iter().map(|it| it.code.as_str()).collect();
        assert_eq!(codes, ["E0004"], "{diagnostics:#?}");
        for number in ["0", "1_000", "0x10", "9_223_372_036_854_775_807"] {
            let (_, diagnostics) = parse(&test(&format!("#[allocation_limit({number})]")), "");
            assert!(diagnostics.is_empty(), "{number}: {diagnostics:#?}");
        }
    }

    #[test]
    fn attributes_that_do_nothing_are_errors() {
        let cases = [
            ("#[tset] fn a() -> () { }", "did you mean `#[test]`?"),
            (
                "#[no_shared] fn a() -> () { }",
                "did you mean `#[no_share]`?",
            ),
            (
                "#[derived(Eq)] struct A { n: Int }",
                "did you mean `#[derive]`?",
            ),
            (
                "#[inline] fn a() -> () { }",
                "the known attributes are `test`, `should_panic`",
            ),
            ("enum E { #[default] A, B }", "the known attributes are"),
            (
                "trait T[A] { #[doc] fn f(self: A) -> Int; }",
                "the known attributes are",
            ),
            (
                "#[test] struct A { n: Int }",
                "before a function that is not `async`",
            ),
            (
                "#[test] async fn a() -> () { }",
                "before a function that is not `async`",
            ),
            (
                "struct A { n: Int } impl A { #[test] fn f(self) -> () { } }",
                "not in an `impl` block",
            ),
            ("#[test(name = \"a\")] fn a() -> () { }", "write `#[test]`"),
            (
                "#[test] #[should_panic(\"x\")] fn a() -> () { }",
                "write `#[should_panic]`",
            ),
            (
                "#[should_panic] fn a() -> () { }",
                "write `#[test]` before the function too",
            ),
            (
                "#[property(iteration = 5)] fn a(n: Int) -> () { }",
                "`#[property(iterations = 32)]`",
            ),
            (
                "#[property(iterations = 0)] fn a(n: Int) -> () { }",
                "a number above 0",
            ),
        ];
        for (src, help) in cases {
            let (program, diagnostics) = parse(src, "test.aic");
            assert_eq!(diagnostics.len(), 1, "{src}: {diagnostics:#?}");
            assert_eq!(diagnostics[0].code, "E1376", "{src}");
            let found = diagnostics[0].help.join(" ");
            assert!(found.contains(help), "{src}: {found}");
            assert_eq!(
                program.expect("program").items.len(),
                src.matches("impl").count() + 1
            );
        }
        let (_, diagnostics) = parse(cases[0].0, "test.aic");
        let fix = &diagnostics[0].suggested_fixes[0];
        assert_eq!(fix.replacement.as_deref(), Some("#[test]"));
        assert_eq!((fix.start, fix.end), (Some(0), Some(7)));
        for src in [
            "#[test] fn a() -> () { }",
            "#[should_panic] #[no_share] #[test] pub(crate) fn a() -> () { }",
            "#[property] fn a(n: Int) -> () { }",
            "#[property(iterations = 5)] fn a(n: Int) -> () { }",
        ] {
            let (_, diagnostics) = parse(src, "test.aic");
            assert!(diagnostics.is_empty(), "{src}: {diagnostics:#?}");
        }
    }

    #[test]
    fn a_derive_is_a_list_of_known_traits_before_a_struct_or_enum() {
        let known = "`Eq`, `Ord`, `Hash`, `Display`, `Debug`, `Clone`";
        let place = "write `#[derive(..)]` before a struct or an enum";
        let cases = [
            ("#[derive] struct A { n: Int }", "names no trait", known),
            ("#[derive()] enum A { B }", "names no trait", known),
            (
                "#[derive(Eq, Eq)] struct A { n: Int }",
                "`Eq` is derived twice",
                "remove one `Eq`",
            ),
            (
                "#[derive(Eq)] #[derive(Ord, Eq)] struct A { n: Int }",
                "`Eq` is derived twice",
                "remove one `Eq`",
            ),
            (
                "#[derive(Debg)] struct A { n: Int }",
                "cannot derive `Debg`",
                "did you mean `Debug`?",
            ),
            (
                "#[derive(PartialOrd)] struct A { n: Int }",
                "cannot derive `PartialOrd`",
                "did you mean `Ord`?",
            ),
            (
                "#[derive(Shape)] struct A { n: Int }",
                "cannot derive `Shape`",
                "write an `impl` block for a trait of the program",
            ),
            (
                "#[derive(\"Eq\")] struct A { n: Int }",
                "takes names of traits",
                known,
            ),
            (
                "#[derive(only = Eq)] struct A { n: Int }",
                "takes names of traits",
                known,
            ),
            ("#[derive(Eq)] fn a() -> () { }", "on a function", place),
            ("#[derive(Eq)] trait A[T] { }", "on a trait", place),
            ("#[derive(Eq)] impl A { }", "on an impl block", place),
            ("#[derive(Eq)] type A = Int;", "on a type alias", place),
            ("enum A { #[derive(Eq)] B }", "on an enum variant", place),
            (
                "struct A { #[derive(Eq)] n: Int }",
                "on a struct field",
                place,
            ),
            (
                "trait A[T] { #[derive(Eq)] const N: Int; }",
                "on a const item",
                place,
            ),
            (
                "trait A[T] { #[derive(Eq)] type N; }",
                "on a type alias",
                place,
            ),
            (
                "impl A[Int] { #[derive(Eq)] type N = Int; }",
                "on a type alias",
                place,
            ),
        ];
        for (src, message, help) in cases {
            let (_, diagnostics) = parse(src, "test.aic");
            let [found] = &diagnostics[..] else {
                panic!("{src}: {diagnostics:#?}");
            };
            assert_eq!(found.code, "E1358", "{src}");
            assert!(found.message.contains(message), "{src}: {found:#?}");
            assert!(found.help.join(" ").contains(help), "{src}: {found:#?}");
        }
        let (_, diagnostics) = parse(cases[4].0, "test.aic");
        let fix = &diagnostics[0].suggested_fixes[0];
        assert_eq!(fix.replacement.as_deref(), Some("Debug"));
        assert_eq!((fix.start, fix.end), (Some(9), Some(13)));
        let src = "#[derive(Eq, Ord, Hash)] #[derive(Display, Debug, Clone)] struct A(Int);";
        let (_, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    }

    #[test]
    fn a_wrong_attribute_argument_does_not_hide_the_next_one() {
        let cases = [
            "#[derive(+, Debg)] struct A { n: Int }",
            "#[derive(Eq, }, Debg)] struct A { n: Int }",
            "#[derive(only = +, Debg)] struct A { n: Int }",
            "#[derive(-, Debg)] struct A { n: Int }",
        ];
        for src in cases {
            let (_, diagnostics) = parse(src, "test.aic");
            let codes: Vec<_> = diagnostics.iter().map(|it| it.code.as_str()).collect();
            assert_eq!(codes, ["E1095", "E1358"], "{src}: {diagnostics:#?}");
        }
    }

    #[test]
    fn reports_async_without_fn_keyword() {
        let src = "async struct Bad { x: Int }";
        let (_program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.iter().any(|d| d.code == "E1052"));
    }

    #[test]
    fn parses_extern_c_function_and_unsafe_block() {
        let src = r#"
extern "C" fn c_abs(x: Int) -> Int effects { };

fn wrap(x: Int) -> Int {
    unsafe { c_abs(x) }
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        assert_eq!(program.items.len(), 2);
        let extern_fn = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        assert!(extern_fn.is_extern);
        assert_eq!(extern_fn.extern_abi.as_deref(), Some("C"));
        assert!(extern_fn.effects.is_empty());

        let wrap_fn = match &program.items[1] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        let tail = wrap_fn.body.tail.as_ref().expect("tail");
        assert!(matches!(tail.kind, ExprKind::UnsafeBlock { .. }));
    }

    #[test]
    fn parses_extern_effects_clause() {
        let src = r#"extern "C" fn puts(s: String) -> Int32 effects { io };"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(extern_fn) = &program.items[0] else {
            panic!("expected function");
        };
        assert!(extern_fn.is_extern);
        assert_eq!(extern_fn.effects, vec!["io".to_string()]);
        assert!(extern_fn.capabilities.is_empty());
    }

    #[test]
    fn parses_total_functions_and_methods() {
        let src = r#"
pub total fn clamp(x: Int) -> Int { x }
total unsafe fn raw(x: Int) -> Int { x }
fn plain() -> Int { let total = 1; total }
fn total() -> Int { 0 }
impl Point {
    total fn norm(self: Point) -> Int { 0 }
    fn other(self: Point) -> Int { 0 }
}
struct Point { x: Int }
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let functions = program
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Function(func) => Some((func.name.as_str(), func.is_total, func.is_unsafe)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            functions,
            vec![
                ("clamp", true, false),
                ("raw", true, true),
                ("plain", false, false),
                ("total", false, false),
            ]
        );
        let Some(Item::Impl(impl_def)) = program
            .items
            .iter()
            .find(|item| matches!(item, Item::Impl(_)))
        else {
            panic!("expected impl");
        };
        let methods = impl_def
            .methods
            .iter()
            .map(|method| (method.name.as_str(), method.is_total))
            .collect::<Vec<_>>();
        assert_eq!(methods, vec![("norm", true), ("other", false)]);
        // The span of a total function starts at `total`.
        let clamp = program
            .items
            .iter()
            .find_map(|item| match item {
                Item::Function(func) if func.name == "clamp" => Some(func),
                _ => None,
            })
            .expect("clamp");
        assert!(src[clamp.span.start..].starts_with("total fn clamp"));
    }

    #[test]
    fn reports_total_on_declarations_that_cannot_be_total() {
        for (src, needle) in [
            (
                "total async fn f() -> Int { 0 }",
                "async function can wait forever",
            ),
            (
                r#"total extern "C" fn abs(x: Int32) -> Int32 effects { };"#,
                "foreign code",
            ),
            (
                "total intrinsic fn aic_x() -> Int effects { };",
                "runtime intrinsic",
            ),
            (
                "trait T[A] { total fn f(self: A) -> Int; }",
                "trait method signatures",
            ),
        ] {
            let (program, diagnostics) = parse(src, "test.aic");
            let total_diags = diagnostics
                .iter()
                .filter(|d| d.code == "E1371")
                .collect::<Vec<_>>();
            assert_eq!(total_diags.len(), 1, "{src}: {diagnostics:#?}");
            assert!(
                total_diags[0].message.contains(needle),
                "{src}: {}",
                total_diags[0].message
            );
            let fix = total_diags[0]
                .suggested_fixes
                .first()
                .expect("E1371 removes `total`");
            assert_eq!(fix.replacement.as_deref(), Some(""));
            assert_eq!(
                &src[fix.start.unwrap()..fix.end.unwrap()],
                "total ",
                "{src}"
            );
            // The declaration still parses, without `total`.
            assert!(program.is_some(), "{src}");
        }
    }

    #[test]
    fn reports_extern_without_effects_clause() {
        let src = r#"extern "C" fn puts(s: String) -> Int32;"#;
        let (program, diagnostics) = parse(src, "test.aic");
        let diag = diagnostics
            .iter()
            .find(|d| d.code == "E2010")
            .unwrap_or_else(|| panic!("expected E2010, diags={diagnostics:#?}"));
        assert!(diag.message.contains("'puts'"), "message={}", diag.message);
        assert!(diag.help.iter().any(|h| h.contains("effects { io }")));
        assert_eq!(diagnostics.len(), 1, "diags={diagnostics:#?}");
        // The declaration still parses so later phases keep checking callers.
        assert!(program.is_some());
    }

    #[test]
    fn reads_the_contract_of_an_extern_function() {
        let clauses = "effects { } requires x > 0 requires x < 9 ensures result == old(x)";
        let src = format!(r#"extern "C" fn f(x: Int) -> Int {clauses};"#);
        let (program, diagnostics) = parse(&src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("a program");
        let Item::Function(func) = &program.items[0] else {
            panic!("no function: {:#?}", program.items);
        };
        assert!(func.is_extern && func.requires.is_some() && func.ensures.is_some());
    }

    #[test]
    fn reports_extern_capabilities_and_a_second_effects_clause() {
        for clause in [
            "effects { io } capabilities { io }",
            "effects { } requires x > 0 capabilities { io }",
            "effects { io } effects { fs }",
        ] {
            let src = format!(r#"extern "C" fn f(x: Int) -> Int {clause};"#);
            let (_program, diagnostics) = parse(&src, "test.aic");
            assert!(
                diagnostics.iter().any(|d| d.code == "E1066"),
                "clause={clause} diags={diagnostics:#?}"
            );
            assert!(
                !diagnostics.iter().any(|d| d.code == "E2010"),
                "clause={clause} diags={diagnostics:#?}"
            );
        }
    }

    #[test]
    fn reports_unsafe_item_without_fn() {
        let src = "unsafe struct Bad { x: Int }";
        let (_program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.iter().any(|d| d.code == "E1068"));
    }

    #[test]
    fn reports_extern_without_abi_string() {
        let src = "extern fn c_abs(x: Int) -> Int;";
        let (_program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.iter().any(|d| d.code == "E1063"));
    }

    #[test]
    fn parses_trait_impl_and_generic_bounds() {
        let src = r#"
trait Order[T];
impl Order[Int];

fn pick[T: Order](a: T, b: T) -> T {
    a
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        assert_eq!(program.items.len(), 3);
    }

    #[test]
    fn parses_where_clause_with_multiple_bounds() {
        let src = r#"
trait A[T];
trait B[T];

fn pick[T](x: T) -> T where T: A + B {
    x
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let function = match &program.items[2] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        assert_eq!(function.generics.len(), 1);
        assert_eq!(function.generics[0].name, "T");
        assert_eq!(
            function.generics[0].bounds,
            vec!["A".to_string(), "B".to_string()]
        );
    }

    #[test]
    fn parses_result_propagation_operator() {
        let src = r#"
fn parse(x: Int) -> Result[Int, Int] {
    Ok(x)
}

fn bump(x: Int) -> Result[Int, Int] {
    let v = parse(x)?;
    Ok(v + 1)
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let function = match &program.items[1] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        let tail = function.body.tail.as_ref().expect("tail expression");
        assert!(matches!(tail.kind, ExprKind::Call { .. }));
        assert!(matches!(
            function.body.stmts[0],
            crate::ast::Stmt::Let {
                expr: Expr {
                    kind: ExprKind::Try { .. },
                    ..
                },
                ..
            }
        ));
    }

    #[test]
    fn parses_mutable_binding_assignment_and_borrow() {
        let src = r#"
fn main() -> Int {
    let mut x = 1;
    let r = &x;
    x = x + 1;
    x
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let function = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        assert!(matches!(
            function.body.stmts[0],
            crate::ast::Stmt::Let { mutable: true, .. }
        ));
        assert!(matches!(
            function.body.stmts[2],
            crate::ast::Stmt::Assign { .. }
        ));
    }

    #[test]
    fn reports_missing_assignment_semicolon() {
        let src = r#"
fn main() -> Int {
    let mut x = 1;
    x = 2
    x
}
"#;
        let (_program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.iter().any(|d| d.code == "E1062"));
    }

    #[test]
    fn parses_float_literals_and_preserves_suffix_metadata() {
        let src = r#"
fn main() -> Float {
    3.125f32 + 2.5e-3f64
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let function = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        assert!(matches!(
            &function.ret_type.kind,
            TypeKind::Named { name, args } if name == "Float" && args.is_empty()
        ));
        let tail = function.body.tail.as_ref().expect("tail expression");
        let ExprKind::Binary { lhs, rhs, .. } = &tail.kind else {
            panic!("expected binary expression");
        };
        assert!(matches!(lhs.kind, ExprKind::Float(v, ..) if (v - 3.125).abs() < 1e-12));
        assert!(matches!(rhs.kind, ExprKind::Float(v, ..) if (v - 2.5e-3).abs() < 1e-12));

        let lhs_meta = lhs
            .float_literal_metadata()
            .expect("expected typed float metadata for lhs");
        assert_eq!(lhs_meta.suffix, FloatLiteralSuffix::F32);
        assert_eq!(lhs_meta.suffix_text, "f32");
        assert_eq!(lhs_meta.kind.width, FloatLiteralWidth::W32);
        assert_eq!(lhs_meta.raw_literal_text, "3.125");
        assert!(lhs_meta.raw_value_span.end < lhs.span.end);

        let rhs_meta = rhs
            .float_literal_metadata()
            .expect("expected typed float metadata for rhs");
        assert_eq!(rhs_meta.suffix, FloatLiteralSuffix::F64);
        assert_eq!(rhs_meta.suffix_text, "f64");
        assert_eq!(rhs_meta.kind.width, FloatLiteralWidth::W64);
        assert_eq!(rhs_meta.raw_literal_text, "2.5e-3");
        assert!(rhs_meta.raw_value_span.end < rhs.span.end);
    }

    #[test]
    fn parses_fixed_width_types_in_function_signatures() {
        let src = r#"
fn widen(
    a: Int8,
    b: Int16,
    c: Int32,
    d: Int64,
    i: Int128,
    e: UInt8,
    f: UInt16,
    g: UInt32,
    h: UInt64,
) -> UInt128 {
    h
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let f = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        let expected = [
            "Int8", "Int16", "Int32", "Int64", "Int128", "UInt8", "UInt16", "UInt32", "UInt64",
        ];
        for (param, expected_name) in f.params.iter().zip(expected.iter()) {
            assert!(matches!(
                &param.ty.kind,
                TypeKind::Named { name, args } if name == expected_name && args.is_empty()
            ));
        }
        assert!(matches!(
            &f.ret_type.kind,
            TypeKind::Named { name, args } if name == "UInt128" && args.is_empty()
        ));
    }

    #[test]
    fn parses_size_primitives_and_canonicalizes_uint_alias() {
        let src = r#"
fn widths(a: ISize, b: USize, c: UInt) -> UInt {
    c
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let f = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        let expected = ["ISize", "USize", "USize"];
        for (param, expected_name) in f.params.iter().zip(expected.iter()) {
            assert!(matches!(
                &param.ty.kind,
                TypeKind::Named { name, args } if name == expected_name && args.is_empty()
            ));
        }
        assert!(matches!(
            &f.ret_type.kind,
            TypeKind::Named { name, args } if name == "USize" && args.is_empty()
        ));
    }

    #[test]
    fn parses_float_primitives_and_preserves_float_alias_spelling() {
        let src = r#"
fn widths(a: Float32, b: Float64, c: Float) -> Float {
    let _a: Float32 = a;
    let _b: Float64 = b;
    let _c: Float = c;
    c
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let f = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        let expected = ["Float32", "Float64", "Float"];
        for (param, expected_name) in f.params.iter().zip(expected.iter()) {
            assert!(matches!(
                &param.ty.kind,
                TypeKind::Named { name, args } if name == expected_name && args.is_empty()
            ));
        }
        assert!(matches!(
            &f.ret_type.kind,
            TypeKind::Named { name, args } if name == "Float" && args.is_empty()
        ));
        let Stmt::Let {
            ty: Some(alias_ty), ..
        } = &f.body.stmts[2]
        else {
            panic!("expected third let with alias type");
        };
        assert!(matches!(
            &alias_ty.kind,
            TypeKind::Named { name, args } if name == "Float" && args.is_empty()
        ));
    }

    #[test]
    fn records_typed_integer_metadata_for_exprs_and_patterns() {
        let src = r#"
fn main() -> Int {
    let a: Int8 = 1i8;
    let b: UInt128 = 340282366920938463463374607431768211455u128;
    match a {
        1i8 => 1,
        _ => 0,
    }
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let f = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        let Stmt::Let { expr, .. } = &f.body.stmts[0] else {
            panic!("expected let statement");
        };
        let expr_meta = expr
            .int_literal_metadata()
            .expect("expected typed int metadata for expression literal");
        assert_eq!(expr_meta.suffix, IntLiteralSuffix::I8);
        assert_eq!(expr_meta.suffix_text, "i8");
        assert_eq!(expr_meta.kind.signedness, IntLiteralSignedness::Signed);
        assert_eq!(expr_meta.kind.width, IntLiteralWidth::W8);
        assert!(expr_meta.raw_value_span.end < expr.span.end);

        let Stmt::Let {
            expr: expr_u128, ..
        } = &f.body.stmts[1]
        else {
            panic!("expected second let statement");
        };
        let expr_u128_meta = expr_u128
            .int_literal_metadata()
            .expect("expected typed int metadata for u128 expression literal");
        assert_eq!(expr_u128_meta.suffix, IntLiteralSuffix::U64);
        assert_eq!(expr_u128_meta.suffix_text, "u128");
        assert_eq!(
            expr_u128_meta.kind.signedness,
            IntLiteralSignedness::Unsigned
        );
        assert_eq!(expr_u128_meta.kind.width, IntLiteralWidth::W128);

        let tail = f.body.tail.as_ref().expect("tail expression");
        let ExprKind::Match { arms, .. } = &tail.kind else {
            panic!("expected match");
        };
        let pattern_meta = arms[0]
            .pattern
            .int_literal_metadata()
            .expect("expected typed int metadata for pattern literal");
        assert_eq!(pattern_meta.suffix, IntLiteralSuffix::I8);
        assert_eq!(pattern_meta.suffix_text, "i8");
        assert_eq!(pattern_meta.kind.signedness, IntLiteralSignedness::Signed);
        assert_eq!(pattern_meta.kind.width, IntLiteralWidth::W8);
    }

    #[test]
    fn reports_invalid_integer_and_float_suffixes_deterministically() {
        let src = r#"
fn bad_int() -> Int { 1i33 }
fn bad_float() -> Float { 1.5u8 }
"#;
        let (_program, diagnostics) = parse(src, "test.aic");
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == "E0009" && d.message.contains("invalid integer literal suffix")),
            "diags={diagnostics:#?}"
        );
        assert!(
            diagnostics.iter().any(|d| d.code == "E0010"
                && d.message.contains("invalid float literal suffix")
                && d.message.contains("u8")),
            "diags={diagnostics:#?}"
        );
    }

    #[test]
    fn parses_char_literals() {
        let src = r#"
fn main() -> Char {
    '\u{1F600}'
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let function = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        let tail = function.body.tail.as_ref().expect("tail expression");
        assert!(matches!(tail.kind, ExprKind::Char('😀')));
    }

    #[test]
    fn parses_template_literals_and_nested_interpolations() {
        let src = r#"
fn main() -> String {
    let name = "Ada";
    f"Hello, {name} {int_to_string(20 + 22)}"
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let function = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };

        let tail = function.body.tail.as_ref().expect("tail expression");
        let ExprKind::TemplateLiteral { template, args } = &tail.kind else {
            panic!("expected parsed template literal AST node");
        };
        assert_eq!(template, "Hello, {0} {1}");
        assert_eq!(args.len(), 2);
        assert!(matches!(args[0].kind, ExprKind::Var(ref name) if name == "name"));
        let ExprKind::Call {
            callee: nested_callee,
            args: nested_args,
            ..
        } = &args[1].kind
        else {
            panic!("expected nested interpolation call");
        };
        assert!(matches!(
            nested_callee.kind,
            ExprKind::Var(ref name) if name == "int_to_string"
        ));
        assert_eq!(nested_args.len(), 1);
        assert!(matches!(
            nested_args[0].kind,
            ExprKind::Binary { op: BinOp::Add, .. }
        ));
    }

    #[test]
    fn expressions_in_a_template_literal_have_their_place_in_the_file() {
        let src = "fn main() -> String {\n    f\"é {size(names)} \\{ {  left + right }\"\n}\n";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(function) = &program.items[0] else {
            panic!("expected function");
        };
        let tail = function.body.tail.as_ref().expect("tail expression");
        let ExprKind::TemplateLiteral { args, .. } = &tail.kind else {
            panic!("expected template literal");
        };
        let text = |expr: &Expr| &src[expr.span.start..expr.span.end];
        let ExprKind::Call {
            callee,
            args: call_args,
            ..
        } = &args[0].kind
        else {
            panic!("expected call");
        };
        assert_eq!(
            [text(&args[0]), text(callee), text(&call_args[0])],
            ["size(names)", "size", "names"]
        );
        let ExprKind::Binary { lhs, rhs, .. } = &args[1].kind else {
            panic!("expected binary expression");
        };
        assert_eq!(
            [text(&args[1]), text(lhs), text(rhs)],
            ["left + right", "left", "right"]
        );
    }

    #[test]
    fn the_digits_of_a_number_in_a_template_literal_have_their_place_in_the_file() {
        let src = "fn main() -> String {\n    f\"é {12u8} {1.5f32} {f\"{7i64}\"}\"\n}\n";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(function) = &program.items[0] else {
            panic!("expected function");
        };
        let tail = function.body.tail.as_ref().expect("tail expression");
        let ExprKind::TemplateLiteral { args, .. } = &tail.kind else {
            panic!("expected template literal");
        };
        let ExprKind::TemplateLiteral { args: inner, .. } = &args[2].kind else {
            panic!("expected template literal in a template literal");
        };
        let text = |span: crate::span::Span| &src[span.start..span.end];
        let digits = |expr: &Expr| {
            let int = expr.int_literal_metadata().map(|meta| meta.raw_value_span);
            let float = expr.float_literal_metadata().map(|it| it.raw_value_span);
            text(int.or(float).expect("a number with a suffix"))
        };
        assert_eq!(
            [digits(&args[0]), digits(&args[1]), digits(&inner[0])],
            ["12", "1.5", "7"]
        );
    }

    #[test]
    fn syntax_errors_in_a_template_literal_have_their_place_in_the_file() {
        for (expression, code, place) in [
            ("  left right", "E1001", "right"),
            ("  left + `", "E0001", "`"),
        ] {
            let src = format!("fn main() -> String {{\n    f\"é {{{expression}}}\"\n}}\n");
            let (_, diagnostics) = parse(&src, "test.aic");
            let error = diagnostics
                .iter()
                .find(|d| d.code == code)
                .unwrap_or_else(|| panic!("no {code} for {expression}: {diagnostics:#?}"));
            assert_eq!(
                &src[error.spans[0].start..error.spans[0].end],
                place,
                "{expression}"
            );
        }
    }

    #[test]
    fn a_format_specifier_names_the_function_to_call() {
        for (inside, place, call) in [
            ("x:.3", ":.3", "`string.float_to_fixed(x, 3)`"),
            (
                "2.0 / x : .10f ",
                ": .10f",
                "`string.float_to_fixed(2.0 / x, 10)`",
            ),
            ("x:.3e", ":.3e", "`string.float_to_exponent(x, 3)`"),
            ("x:e", ":e", "`string.float_to_exponent(x, 2)`"),
            ("x:>8", ":>8", "`string.float_to_fixed(x, 2)`"),
            (
                "x:.999999999999999999999",
                ":.999999999999999999999",
                "`string.float_to_fixed(x, 2)`",
            ),
            ("x:", ":", "`string.float_to_fixed(x, 2)`"),
            ("x:#x", ":#x", "`string.float_to_fixed(x, 2)`"),
        ] {
            let src = format!("fn text(x: Float) -> String {{\n    f\"é {{{inside}}} m\"\n}}\n");
            let (_, diagnostics) = parse(&src, "test.aic");
            let [error] = diagnostics.as_slice() else {
                panic!("{inside}: {diagnostics:#?}");
            };
            assert_eq!(error.code, "E1001");
            assert_eq!(error.message, "an f-string has no format specifiers");
            let span = &error.spans[0];
            assert_eq!(&src[span.start..span.end], place, "{inside}");
            assert!(error.help[0].contains(call), "{:?}", error.help);
        }
    }

    #[test]
    fn parses_template_literal_escaped_braces_without_interpolation() {
        let src = r#"
fn main() -> String {
    f"left \{mid\} right"
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let function = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        let tail = function.body.tail.as_ref().expect("tail expression");
        assert!(matches!(
            &tail.kind,
            ExprKind::String(value) if value == "left {mid} right"
        ));
    }

    #[test]
    fn parses_template_literal_double_braces_without_interpolation() {
        let src = r#"
fn main() -> String {
    f"left {{mid}} right"
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let function = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        let tail = function.body.tail.as_ref().expect("tail expression");
        assert!(matches!(
            &tail.kind,
            ExprKind::String(value) if value == "left {mid} right"
        ));
    }

    #[test]
    fn a_wrong_escape_in_a_template_literal_is_shown_as_in_the_source() {
        let (_, diagnostics) = parse(r#"fn main() -> Int { f"\q"; 0 }"#, "test.aic");
        assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
        assert_eq!(diagnostics[0].code, "E0005");
        assert_eq!(diagnostics[0].message, r"unsupported escape sequence '\q'");
    }

    #[test]
    fn reports_unescaped_closing_brace_in_template_literal() {
        let src = r#"
fn main() -> String {
    f"oops }"
}
"#;
        let (_program, diagnostics) = parse(src, "test.aic");
        assert!(
            diagnostics
                .iter()
                .any(|d| d.code == "E1001" && d.message.contains("unescaped '}'")),
            "diags={diagnostics:#?}"
        );
    }
    #[test]
    fn parses_typed_holes_in_all_supported_type_positions() {
        let src = r#"
struct Boxed {
    value: _,
}

fn passthrough(x: _) -> _ {
    let y: _ = x;
    y
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        assert_eq!(program.items.len(), 2);

        let strukt = match &program.items[0] {
            Item::Struct(s) => s,
            _ => panic!("expected struct"),
        };
        assert!(matches!(strukt.fields[0].ty.kind, TypeKind::Hole));

        let function = match &program.items[1] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        assert!(matches!(function.params[0].ty.kind, TypeKind::Hole));
        assert!(matches!(function.ret_type.kind, TypeKind::Hole));
        let Stmt::Let { ty, .. } = &function.body.stmts[0] else {
            panic!("expected let statement");
        };
        let Some(let_ty) = ty else {
            panic!("expected let type annotation");
        };
        assert!(matches!(let_ty.kind, TypeKind::Hole));
    }

    #[test]
    fn parses_bitwise_and_shift_precedence() {
        let src = r#"
fn main() -> Int {
    1 | 2 ^ 3 & 4 << 1
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let function = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        let tail = function.body.tail.as_ref().expect("tail expression");
        let ExprKind::Binary {
            op: BinOp::BitOr,
            lhs: _,
            rhs,
        } = &tail.kind
        else {
            panic!("expected top-level bitwise or");
        };
        let ExprKind::Binary {
            op: BinOp::BitXor,
            lhs: _,
            rhs,
        } = &rhs.kind
        else {
            panic!("expected xor nested under bitwise or");
        };
        let ExprKind::Binary {
            op: BinOp::BitAnd,
            lhs: _,
            rhs,
        } = &rhs.kind
        else {
            panic!("expected and nested under xor");
        };
        assert!(matches!(rhs.kind, ExprKind::Binary { op: BinOp::Shl, .. }));
    }

    #[test]
    fn parses_compound_bitwise_assignments() {
        let src = r#"
fn main() -> Int {
    let mut x = 0xFF;
    x &= 0x0F;
    x |= 0xF0;
    x ^= 0xAA;
    x <<= 1;
    x >>= 1;
    x >>>= 1;
    x
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let function = match &program.items[0] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        for (index, expected) in [
            BinOp::BitAnd,
            BinOp::BitOr,
            BinOp::BitXor,
            BinOp::Shl,
            BinOp::Shr,
            BinOp::Ushr,
        ]
        .iter()
        .enumerate()
        {
            let stmt = &function.body.stmts[index + 1];
            let Stmt::Assign { op, .. } = stmt else {
                panic!("expected assignment statement");
            };
            assert_eq!(op.as_ref(), Some(expected));
        }
    }

    #[test]
    fn parses_struct_field_defaults() {
        let src = r#"
struct Config {
    port: Int = 40 + 2,
    enabled: Bool = true,
    retries: Int,
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let strukt = match &program.items[0] {
            Item::Struct(s) => s,
            _ => panic!("expected struct"),
        };
        assert_eq!(strukt.fields.len(), 3);
        assert!(matches!(
            strukt.fields[0]
                .default_value
                .as_ref()
                .map(|expr| &expr.kind),
            Some(ExprKind::Binary { op: BinOp::Add, .. })
        ));
        assert!(matches!(
            strukt.fields[1]
                .default_value
                .as_ref()
                .map(|expr| &expr.kind),
            Some(ExprKind::Bool(true))
        ));
        assert!(strukt.fields[2].default_value.is_none());
    }
    #[test]
    fn parses_named_call_arguments_metadata() {
        let src = r#"
fn connect(host: Int, port: Int, timeout_ms: Int, retry: Bool) -> Int {
    if retry { host + port + timeout_ms } else { 0 }
}

fn main() -> Int {
    connect(timeout_ms: 30, retry: true, host: 10, port: 2)
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        let program = program.expect("program");
        let function = match &program.items[1] {
            Item::Function(f) => f,
            _ => panic!("expected function"),
        };
        let tail = function.body.tail.as_ref().expect("tail");
        let ExprKind::Call {
            arg_names, args, ..
        } = &tail.kind
        else {
            panic!("expected call expression");
        };
        assert_eq!(args.len(), 4);
        assert_eq!(
            arg_names,
            &vec![
                Some("timeout_ms".to_string()),
                Some("retry".to_string()),
                Some("host".to_string()),
                Some("port".to_string())
            ]
        );
    }

    #[test]
    fn reports_positional_argument_after_named_in_call() {
        let src = r#"
fn connect(host: Int, port: Int, timeout_ms: Int, retry: Bool) -> Int {
    if retry { host + port + timeout_ms } else { 0 }
}

fn main() -> Int {
    connect(host: 10, 2, timeout_ms: 30, retry: true)
}
"#;
        let (_, diagnostics) = parse(src, "test.aic");
        assert!(
            diagnostics.iter().any(|d| d.code == "E1092"),
            "diags={diagnostics:#?}"
        );
    }

    fn parse_terminating(src: &str) -> (Option<crate::ast::Program>, Vec<String>) {
        let (program, diagnostics, stats) = super::parse_with_stats(src, "test.aic");
        assert!(
            !stats.budget_exhausted,
            "parser exhausted its step budget: {stats:?} diags={diagnostics:#?}"
        );
        assert!(
            stats.steps <= stats.tokens * 32 + 512,
            "parser used too many steps for {} tokens: {stats:?}",
            stats.tokens
        );
        let codes = diagnostics.iter().map(|d| d.code.clone()).collect();
        (program, codes)
    }

    fn item_names(program: &crate::ast::Program) -> Vec<String> {
        program
            .items
            .iter()
            .map(|item| match item {
                Item::Function(f) => format!("fn {}", f.name),
                Item::Struct(s) => format!("struct {}", s.name),
                Item::Enum(e) => format!("enum {}", e.name),
                Item::Trait(t) => format!("trait {}", t.name),
                Item::Impl(i) => format!("impl {}", i.trait_name),
                Item::Effect(e) => format!("effect {}", e.name),
            })
            .collect()
    }

    #[test]
    fn trait_associated_type_does_not_hide_a_default_body() {
        let src = r#"
trait Shape[T] {
    type Output;
    type Other: Show + Eq;
    fn area(self: T) -> Int { 0 }
}

struct Sq { s: Int }

fn main() -> Int { 0 }
"#;
        let (program, codes) = parse_terminating(src);
        assert!(codes.is_empty(), "codes={codes:?}");
        let program = program.expect("program");
        assert_eq!(
            item_names(&program),
            vec!["trait Shape", "struct Sq", "fn main"]
        );
        let Item::Trait(shape) = &program.items[0] else {
            panic!("expected trait");
        };
        assert_eq!(shape.methods.len(), 1);
        assert_eq!(shape.methods[0].name, "area");
        assert!(shape.methods[0].is_default);
        let types: Vec<_> = (shape.types.iter())
            .map(|it| crate::ast::associated_type_text(it, &|ty| format!("{ty:?}")))
            .collect();
        assert_eq!(types, ["type Output;", "type Other: Show + Eq;"]);
    }

    #[test]
    fn trait_associated_type_forms_report_e1084() {
        for member in [
            "type Output = Int;",
            "pub type Output;",
            "type Output[U];",
            "type Output: Iterator[Item = Int];",
            "#[doc(\"x\")] type Output: Show = Int;",
        ] {
            let src = format!(
                "trait Shape[T] {{\n    {member}\n    fn area(self: T) -> Int;\n}}\n\nfn main() -> Int {{ 0 }}\n"
            );
            let (program, codes) = parse_terminating(&src);
            assert!(
                codes.iter().any(|c| c == "E1084"),
                "member={member} codes={codes:?}"
            );
            assert!(
                !codes.iter().any(|c| c == "E1082"),
                "member={member} codes={codes:?}"
            );
            let program = program.expect("program");
            assert_eq!(item_names(&program), vec!["trait Shape", "fn main"]);
            let Item::Trait(shape) = &program.items[0] else {
                panic!("expected trait");
            };
            assert_eq!(shape.methods.len(), 1, "member={member}");
        }
    }

    #[test]
    fn a_trait_and_an_impl_can_have_constants() {
        let src = r#"
trait Limits[T] {
    const MAX: Int;
    /// The smallest one.
    const MIN: Int = 3;
    fn max(self: T) -> Int;
}
struct Sq { s: Int }
impl Limits[Sq] { const MAX: Int = 9; fn max(self: Sq) -> Int { 1 } }
impl Sq { pub const SIDES: Int = 4; }
"#;
        let (program, codes) = parse_terminating(src);
        assert!(codes.is_empty(), "codes={codes:?}");
        let program = program.expect("program");
        let members = |item: &Item| -> Vec<_> {
            let methods = match item {
                Item::Trait(def) => &def.methods,
                Item::Impl(def) => &def.methods,
                _ => panic!("expected a trait or an impl"),
            };
            let methods = methods.iter();
            methods
                .map(|it| (it.name.clone(), it.is_const, it.is_default))
                .collect()
        };
        let member = |name: &str, is_const, is_default| (name.to_string(), is_const, is_default);
        assert_eq!(
            members(&program.items[0]),
            [
                member("MAX", true, false),
                member("MIN", true, true),
                member("max", false, false)
            ]
        );
        let of_impl = [member("MAX", true, false), member("max", false, false)];
        assert_eq!(members(&program.items[2]), of_impl);
        assert_eq!(members(&program.items[3]), [member("SIDES", true, false)]);
    }

    #[test]
    fn a_constant_of_an_impl_has_a_value() {
        for member in ["const MAX: Int;", "const MAX = 3;", "const: Int = 3;"] {
            let src =
                format!("struct Sq {{ s: Int }}\nimpl Sq {{ {member} fn one() -> Int {{ 1 }} }}\n");
            let (program, codes) = parse_terminating(&src);
            assert!(!codes.is_empty(), "member={member}");
            let program = program.expect("program");
            assert_eq!(item_names(&program), vec!["struct Sq", "impl Sq"]);
        }
    }

    #[test]
    fn a_path_with_type_arguments_names_a_constant_without_parentheses() {
        let (program, codes) = parse_terminating("fn f() -> Int { Stack::SIZE::[Int] + 1 }\n");
        assert!(codes.is_empty(), "codes={codes:?}");
        let program = program.expect("program");
        let Item::Function(func) = &program.items[0] else {
            panic!("expected a function");
        };
        let Some(ExprKind::Binary { lhs, .. }) = func.body.tail.as_ref().map(|it| &it.kind) else {
            panic!("expected a sum");
        };
        assert!(matches!(
            &lhs.kind,
            ExprKind::Call { is_path: true, args, type_args, .. } if args.is_empty() && type_args.len() == 1
        ));
        let (_, codes) = parse_terminating("fn f() -> Int { size::[Int] }\n");
        assert_eq!(codes, vec!["E1312"]);
    }

    #[test]
    fn trait_default_bodies_with_nested_blocks_are_kept() {
        let src = r#"
trait Count[T] {
    fn count(self: T) -> Int {
        if true { 1 } else { match 2 { _ => { 3 } } }
    }
    async fn later(self: T) -> Int { 0 }
    fn nothing(self: T) -> () {}
    fn plain(self: T) -> Int;
}

fn main() -> Int { 0 }
"#;
        let (program, codes) = parse_terminating(src);
        assert!(codes.is_empty(), "codes={codes:?}");
        let program = program.expect("program");
        let Item::Trait(count) = &program.items[0] else {
            panic!("expected trait");
        };
        let methods: Vec<_> = count
            .methods
            .iter()
            .map(|m| (m.name.as_str(), m.is_default, m.body.tail.is_some()))
            .collect();
        assert_eq!(
            methods,
            vec![
                ("count", true, true),
                ("later", true, true),
                ("nothing", true, false),
                ("plain", false, false),
            ]
        );
        assert_eq!(item_names(&program), vec!["trait Count", "fn main"]);
    }

    #[test]
    fn a_trait_method_keeps_each_clause_of_its_contract() {
        let src = r#"
trait Half[T] {
    fn half(self: T, n: Int) -> Int requires n > 0 ensures result < n { n / 2 }
    fn plain(self: T) -> Int requires true requires false ensures true;
}

fn main() -> Int { 0 }
"#;
        let (program, codes) = parse_terminating(src);
        assert!(codes.is_empty(), "{codes:?}");
        let program = program.expect("program");
        let Item::Trait(half) = &program.items[0] else {
            panic!("expected trait");
        };
        let clauses = half.methods.iter().map(|method| {
            let requires = method.requires_clauses().len();
            (method.is_default, requires, method.ensures_clauses().len())
        });
        assert_eq!(clauses.collect::<Vec<_>>(), [(true, 1, 1), (false, 2, 1)]);

        let (_, codes) = parse_terminating("trait A[T] { fn f(self: T) -> Int requires true }\n");
        assert_eq!(codes, vec!["E1089"]);
    }

    #[test]
    fn an_impl_keeps_its_types_constants_and_methods() {
        let src = r#"
struct Sq { s: Int }

impl Sq {
    type Output = Int;
    const SIDES: Int = 4;
    fn area(self: Sq) -> Int { self.s * self.s }
}

fn main() -> Int { 0 }
"#;
        let (program, codes) = parse_terminating(src);
        // The `impl` has no trait. `associated_types` reports that.
        assert!(codes.is_empty(), "codes={codes:?}");
        let program = program.expect("program");
        assert_eq!(
            item_names(&program),
            vec!["struct Sq", "impl Sq", "fn main"]
        );
        let Item::Impl(imp) = &program.items[1] else {
            panic!("expected impl");
        };
        assert_eq!(imp.types.len(), 1);
        assert_eq!(imp.methods.len(), 2);
    }

    #[test]
    fn trait_missing_closing_brace_recovers_following_items() {
        let src = r#"
trait Shape[T] {
    type Output = Int;
    fn area(self: T) -> Int;

struct Sq { s: Int }

fn main() -> Int { 0 }
"#;
        let (program, codes) = parse_terminating(src);
        assert!(codes.iter().any(|c| c == "E1084"), "codes={codes:?}");
        assert!(codes.iter().any(|c| c == "E1086"), "codes={codes:?}");
        let program = program.expect("program");
        assert_eq!(item_names(&program), vec!["struct Sq", "fn main"]);
    }

    /// The error covers the rest of the file, and the parser still sees its end.
    #[test]
    fn forms_of_other_languages_without_their_end_terminate() {
        let cases = [
            "class C { a: Int",
            "class C { fn f(self) -> Int { 1 }",
            "interface I { fn f(self) -> Int;",
            "type I interface { fn f() -> Int;",
            "let x = f(1",
            "fn main() -> Int { try { f();",
            "fn main() -> Int { delete x.a[0",
            "fn main() -> Int { go f(1",
            "fn main() -> Int { defer { f();",
        ];
        for src in cases {
            let (_program, codes) = parse_terminating(src);
            assert!(codes.contains(&"E1325".to_string()), "{src:?} {codes:?}");
        }
    }

    #[test]
    fn malformed_trait_and_impl_members_terminate() {
        let cases = [
            "trait T[A] { type }",
            "trait T[A] { const }",
            "trait T[A] { type type type }",
            "trait T[A] { fn f(self: A) -> Int { ",
            "trait T[A] { fn f(self: A) -> Int { } } }",
            "trait T[A] { 1 2 3 ; ; } fn main() -> Int { 0 }",
            "trait T[A] { pub } struct S { x: Int }",
            "trait T[A] { #[x] } enum E { A }",
            "impl S { type const fn } fn main() -> Int { 0 }",
            "impl S { fn f() -> Int { { { } } struct X { a: Int }",
            "impl S { } } } type",
            "trait struct enum impl type const fn",
            "pub priv pub",
            "# [ # [",
        ];
        for src in cases {
            let (_program, codes) = parse_terminating(src);
            assert!(!codes.is_empty(), "expected diagnostics for {src:?}");
            assert!(
                !codes.iter().any(|c| c == "E1099"),
                "src={src:?} codes={codes:?}"
            );
        }
    }

    #[test]
    fn exhausted_step_budget_stops_parser_with_e1099() {
        let src = "struct S { x: Int }\nfn main() -> Int { let a = 1; let b = 2; a + b }\n";
        let (_program, diagnostics, stats) =
            super::parse_with_step_budget(src, "test.aic", Some(12));
        assert!(stats.budget_exhausted, "stats={stats:?}");
        assert_eq!(stats.budget, 12);
        let e1099: Vec<_> = diagnostics.iter().filter(|d| d.code == "E1099").collect();
        assert_eq!(e1099.len(), 1, "diags={diagnostics:#?}");
        assert!(e1099[0].message.contains("without making progress"));
        // Steps stay bounded after exhaustion: every loop sees EOF and unwinds.
        assert!(stats.steps < 12 + 64, "stats={stats:?}");
    }

    #[test]
    fn step_budget_is_token_proportional() {
        assert_eq!(super::parser_step_budget(0), super::PARSER_STEP_BUDGET_BASE);
        assert_eq!(
            super::parser_step_budget(10),
            10 * super::PARSER_STEPS_PER_TOKEN + super::PARSER_STEP_BUDGET_BASE
        );
        assert_eq!(super::parser_step_budget(usize::MAX), usize::MAX);

        let src = "fn main() -> Int { 0 }\n".repeat(200);
        let (_program, diagnostics, stats) = super::parse_with_stats(&src, "test.aic");
        assert!(diagnostics.is_empty(), "diags={diagnostics:#?}");
        assert!(!stats.budget_exhausted);
        assert_eq!(stats.budget, super::parser_step_budget(stats.tokens));
        assert!(stats.steps < stats.budget / 4, "stats={stats:?}");
    }

    #[test]
    fn return_parses_as_expression_in_arms_and_block_tails() {
        let src = r#"
fn f(x: Option[Int]) -> Int {
    let a = match x {
        Some(v) => v,
        None => return 0,
    };
    if a > 1 { a } else { return -1 }
}

fn g() -> () {
    if true { return } else { () }
}
"#;
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Function(f) = &program.items[0] else {
            panic!("expected fn");
        };
        let Stmt::Let { expr, .. } = &f.body.stmts[0] else {
            panic!("expected let");
        };
        let ExprKind::Match { arms, .. } = &expr.kind else {
            panic!("expected match");
        };
        assert!(matches!(
            &arms[1].body.kind,
            ExprKind::Return { expr: Some(value) } if matches!(value.kind, ExprKind::Int(0, ..))
        ));
        let ExprKind::If { else_block, .. } = &f.body.tail.as_ref().expect("tail").kind else {
            panic!("expected if tail");
        };
        assert!(else_block.stmts.is_empty());
        assert!(matches!(
            else_block.tail.as_deref().map(|e| &e.kind),
            Some(ExprKind::Return { expr: Some(_) })
        ));
        let Item::Function(g) = &program.items[1] else {
            panic!("expected fn");
        };
        let ExprKind::If { then_block, .. } = &g.body.tail.as_ref().expect("tail").kind else {
            panic!("expected if tail");
        };
        assert!(matches!(
            then_block.tail.as_deref().map(|e| &e.kind),
            Some(ExprKind::Return { expr: None })
        ));
    }

    #[test]
    fn return_statement_without_semicolon_mid_block_still_reports_e1034() {
        let src = "fn f() -> Int {\n    return 1\n    let x = 2;\n    x\n}\n";
        let (_program, diagnostics) = parse(src, "test.aic");
        assert!(
            diagnostics.iter().any(|d| d.code == "E1034"),
            "{diagnostics:#?}"
        );
    }

    #[test]
    fn underscore_discards_in_let_and_for() {
        let stmts = body_stmts(
            "fn f(v: Vec[Int]) -> () { let _ = g(); let _: Int = 2; for _ in 0..3 { h(); } for _ in 0..=3 { h(); } for _ in v { h(); }; }",
        );
        assert_eq!(stmts.len(), 5);
        let discard = |stmt: &Stmt| match stmt {
            Stmt::Let {
                name, mutable, ty, ..
            } => (name.clone(), *mutable, ty.is_some()),
            other => panic!("expected let, found {other:?}"),
        };
        assert_eq!(discard(&stmts[0]), ("_".to_string(), false, false));
        assert_eq!(discard(&stmts[1]), ("_".to_string(), false, true));
        // Only the iterator form has an item to clean up before the body.
        let discards_item = |stmt: &Stmt| {
            assert!(matches!(stmt, Stmt::Expr { .. }), "{stmt:?}");
            format!("{stmt:?}").contains(crate::ast::FOR_DISCARD_ITEM_BUILTIN)
        };
        assert!(!discards_item(&stmts[2]));
        assert!(!discards_item(&stmts[3]));
        assert!(discards_item(&stmts[4]));
    }

    #[test]
    fn misplaced_underscores_report_one_error() {
        for (body, code) in [
            ("let mut _ = 1;", "E1031"),
            ("let x = _;", "E1041"),
            ("for (_ in 0..3) { }", "E1326"),
        ] {
            let src = format!("fn main() -> Int {{ {body} 0 }}\n");
            let (_program, diagnostics) = parse(&src, "test.aic");
            let codes = diagnostics
                .iter()
                .map(|d| d.code.as_str())
                .collect::<Vec<_>>();
            assert_eq!(codes, [code], "{body}\n{diagnostics:#?}");
        }

        let src = "fn main() -> Int { let mut _ = 1; 0 }\n";
        let (_program, diagnostics) = parse(src, "test.aic");
        let fix = &diagnostics[0].suggested_fixes[0];
        let (start, end) = (fix.start.expect("start"), fix.end.expect("end"));
        let replacement = fix.replacement.as_deref().expect("replacement");
        assert_eq!(
            format!("{}{replacement}{}", &src[..start], &src[end..]),
            "fn main() -> Int { let _ = 1; 0 }\n"
        );
    }

    #[test]
    fn a_name_that_starts_with_two_underscores_has_one_error() {
        for (src, name) in [
            ("fn main() -> Int { let __a = 1; __a }", "__a"),
            ("fn main() -> Int { let mut __a = 1; __a = 2; __a += 1; __a }", "__a"),
            ("fn main() -> Int { let __a: Int = 1; 2 }", "__a"),
            ("fn main() -> Int { let ___ = 1; ___ }", "___"),
            ("fn main() -> Int { let __ = 1; 2 }", "__"),
            ("fn main() -> Int { let __1 = 1; __1 }", "__1"),
            ("fn __f() -> Int { 1 } fn main() -> Int { __f() }", "__f"),
            ("fn f(__x: Int) -> Int requires __x > 0 { __x }", "__x"),
            ("fn main() -> Int { f(__x: 1) }", "__x"),
            ("struct P { __x: Int } fn f(p: P) -> Int { P { __x: 1 }.__x + p.__x }", "__x"),
            ("struct __P { x: Int } fn f(p: __P) -> __P { __P { x: 1 } }", "__P"),
            ("enum E { __A, B(Int) } fn f(e: E) -> Int { match e { __A => 1, B(n) => n } }", "__A"),
            ("enum E { __A { x: Int }, B } fn f(e: E) -> Int { match e { E::__A { x } => x, B => 0 } }", "__A"),
            ("type __I = Int; fn f() -> __I { 1 as __I }", "__I"),
            ("const __C: Int = 1; fn f() -> Int { __C }", "__C"),
            ("trait T { fn __m(self) -> Int; } fn f(x: Int) -> Int { x.__m() }", "__m"),
            ("fn f[__T](x: __T) -> __T { x }", "__T"),
            ("effect __e;", "__e"),
            ("fn f() -> Int { match Some(1) { Some(__v) => __v, None => 0 } }", "__v"),
            ("fn f() -> Int { let (__a, b) = (1, 2); __a + b }", "__a"),
            ("fn f(p: P) -> Int { let P { x: __y } = p; __y }", "__y"),
            ("fn f() -> Int { let g = |__a: Int| -> Int { __a }; g(1) }", "__a"),
            ("fn f() -> () { for __i in 0..3 { g(__i); } }", "__i"),
            ("fn f() -> String { f\"{__a} {__a}\" }", "__a"),
            ("module __m;", "__m"),
            ("import a.__m;", "__m"),
            ("#[__a] fn f() -> Int { 1 }", "__a"),
            ("#[derive(__D)] struct P { x: Int }", "__D"),
        ] {
            let (_, diagnostics) = parse(src, "test.aic");
            let [found] = &diagnostics[..] else {
                panic!("{src}: {diagnostics:#?}");
            };
            let message = format!("a name cannot start with two underscores: `{name}`");
            assert_eq!((found.code.as_str(), &found.message), ("E0011", &message));
            let place = &found.spans[0];
            assert_eq!(&src[place.start..place.end], name, "{src}");
            assert_eq!(src.find(name), Some(place.start), "{src}");
            // A new name must stand at each place, and that is a choice of the author.
            assert!(found.suggested_fixes.is_empty(), "{src}");
        }
    }

    #[test]
    fn an_error_of_another_kind_stays_beside_a_wrong_name() {
        for (src, codes) in [
            (
                "fn f() -> Int { let __a = 1; let __b = 2; __b + __a }",
                vec!["E0011"; 2],
            ),
            ("fn f() -> Int { let __a = ; __a }", vec!["E0011", "E1041"]),
            ("fn f() -> Int { let _ _a = 1; 2 }", vec!["E1032"]),
        ] {
            assert_eq!(error_codes(src), codes, "{src}");
        }
    }

    #[test]
    fn one_underscore_and_underscores_inside_a_name_are_valid() {
        for src in [
            "fn f() -> Int { let _ = 1; let _a = 2; let _1 = 3; let a__b = 1__0; let a__ = _a; a__ }",
            "fn f() -> Int { let (_, _a, _) = (1, 2, 3); _a }",
            "fn f() -> Int { let g = |_a: Int, _b: Int| -> Int { _b }; g(1, 2) }",
            "fn f() -> Int { match (1, 2) { (_, _a) => _a } }",
            "fn f() -> () { for _ in 0..3 { g(); } }",
            "fn f() -> () { '__a: loop { break '__a; } }",
            "fn f() -> String { /* __a */ f\"__a\" }",
        ] {
            assert_eq!(error_codes(src), [""; 0], "{src}");
        }
    }

    fn error_codes(src: &str) -> Vec<String> {
        let (_, diagnostics) = parse(src, "test.aic");
        diagnostics.iter().map(|d| d.code.clone()).collect()
    }

    #[test]
    fn missing_comma_after_a_receiver_is_one_error_with_a_fix() {
        // #520: each of these was accepted, or cascaded, without the comma.
        for (container, end) in [("impl P", " { x }"), ("trait T[A]", ";")] {
            for receiver in ["self", "self: P", "&self", "&mut self"] {
                // No known attribute goes before a parameter, so `#[note]` is one more error.
                for (rest, others) in [
                    ("x: Int", vec![]),
                    ("#[note] x: Int", vec!["E1376"]),
                    ("x: Int, y: Int,", vec![]),
                ] {
                    let src =
                        format!("{container} {{ fn g({receiver} {rest}) -> Int{end} }} fn h() -> Int {{ 0 }}");
                    let (program, mut diagnostics) = parse(&src, "test.aic");
                    diagnostics.sort_by(|a, b| a.code.cmp(&b.code));
                    assert_eq!(
                        diagnostics.len(),
                        1 + others.len(),
                        "{src}\n{diagnostics:#?}"
                    );
                    assert_eq!(diagnostics[0].code, "E1024", "{src}");
                    assert_eq!(program.expect("program").items.len(), 2, "{src}");
                    let fix = &diagnostics[0].suggested_fixes[0];
                    let (start, stop) = (fix.start.expect("start"), fix.end.expect("end"));
                    let replacement = fix.replacement.as_deref().expect("replacement");
                    let fixed = format!("{}{replacement}{}", &src[..start], &src[stop..]);
                    assert_eq!(
                        fixed,
                        src.replace(&format!("({receiver} "), &format!("({receiver}, "))
                    );
                    assert_eq!(error_codes(&fixed), others, "{fixed}");
                }
                for rest in ["", ",", ", x: Int", ", x: Int, y: Int,"] {
                    let src = format!("{container} {{ fn g({receiver}{rest}) -> Int{end} }}");
                    assert_eq!(error_codes(&src), Vec::<String>::new(), "{src}");
                }
            }
        }
        for src in [
            "fn f(a: Int b: Int) -> Int { a }",
            "impl P { fn g(self x) -> Int { 0 } }",
            "impl P { fn g(self &self) -> Int { 0 } }",
        ] {
            assert_eq!(error_codes(src), ["E1024"], "{src}");
        }
        // `mut self` is not a receiver form.
        assert_eq!(
            error_codes("impl P { fn g(mut self) -> Int { 0 } }"),
            ["E1022"]
        );
    }

    #[test]
    fn pub_tuple_fields_take_parenthesized_types() {
        let src = "struct S(pub (Int, Int), pub(crate) Int, pub(crate) (Int, Int), pub (Int), pub (), pub ((Int, Int), Int), pub (Fn(Int) -> Int), pub Int, priv (Int, Int), (Int, Int),);";
        let (program, diagnostics) = parse(src, "test.aic");
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        let program = program.expect("program");
        let Item::Struct(s) = &program.items[0] else {
            panic!("expected struct");
        };
        use crate::ast::Visibility::{Crate, Private, Public};
        let fields = s
            .fields
            .iter()
            .map(|field| (field.visibility, super::render_type_expr(&field.ty)))
            .collect::<Vec<_>>();
        let expected = [
            (Public, "(Int, Int)"),
            (Crate, "Int"),
            (Crate, "(Int, Int)"),
            (Public, "Int"),
            (Public, "()"),
            (Public, "((Int, Int), Int)"),
            (Public, "Fn(Int) -> Int"),
            (Public, "Int"),
            (Private, "(Int, Int)"),
            (Private, "(Int, Int)"),
        ]
        .map(|(visibility, ty)| (visibility, ty.to_string()));
        assert_eq!(fields, expected);

        for (field, code) in [
            ("pub(crat) Int", "E1090"),
            ("pub(crat) (Int, Int)", "E1090"),
            ("pub(self) dyn Show", "E1090"),
            ("pub(crate Int", "E1090"),
            ("pub(crate)", "E1026"),
            ("pub (Int, Int) Int", "E1014"),
            ("pub () Int", "E1014"),
            ("pub (Int, Int", "E1014"),
        ] {
            let src = format!("struct S({field});");
            assert_eq!(error_codes(&src), [code], "{src}");
        }
        // Outside tuple fields, `pub (` is always a restriction.
        assert_eq!(error_codes("struct S { pub (a): Int }"), ["E1090", "E1012"]);
    }

    #[test]
    fn assignment_indexes_may_contain_braces() {
        let stmts = body_stmts(
            "fn f() -> () { v[{0}] = 1; v[{0}] += 1; v[{ let i = 1; i }].x[{0}][g({ 1 })].0 = 2; v[if c { 0 } else { 1 }] = 3; v[match k { 1 => 0, _ => 1 }] -= 4; v[At { i: 1 }.i] = 5; v[At {}.i] = 6; v[{ w[{0}] = 7; 0 }] = 8; }",
        );
        assert_eq!(
            stmts.iter().map(rendered_place).collect::<Vec<_>>(),
            [
                "v[_]",
                "v[_]",
                "v[_].x[_][_].0",
                "v[_]",
                "v[_]",
                "v[_]",
                "v[_]",
                "v[_]"
            ]
        );

        let stmts = body_stmts("fn f() -> () { v[{0}]; v[{0}] == 1; v[{0}].go(); g(v[{0}]); }");
        assert!(stmts.iter().all(|stmt| matches!(stmt, Stmt::Expr { .. })));

        for (stmt, code) in [
            ("v[{0] = 1;", "E1030"),
            ("v[{0}) = 1;", "E1035"),
            ("v[a; b] = 1;", "E1035"),
            ("v[{0} = 1;", "E1035"),
        ] {
            let src = format!("fn f() -> () {{ {stmt} }}");
            assert_eq!(
                error_codes(&src).first().map(String::as_str),
                Some(code),
                "{src}"
            );
        }
    }

    #[test]
    fn empty_braces_after_a_head_are_its_block() {
        let is_name =
            |expr: &Expr, name: &str| matches!(&expr.kind, ExprKind::Var(found) if found == name);
        let empty = |block: &crate::ast::Block| block.stmts.is_empty() && block.tail.is_none();
        let exprs = |src: &str| {
            body_stmts(src)
                .into_iter()
                .map(|stmt| match stmt {
                    Stmt::Expr { expr, .. } => expr.kind,
                    other => panic!("expected expression statement, found {other:?}"),
                })
                .collect::<Vec<_>>()
        };

        let kinds = exprs(
            "fn f(x: Bool) -> Int { if x {} while x {} match x {} if x {} else if y {} else {} 0 }",
        );
        let ExprKind::If {
            cond, then_block, ..
        } = &kinds[0]
        else {
            panic!("{:?}", kinds[0]);
        };
        assert!(is_name(cond, "x") && empty(then_block));
        let ExprKind::While { cond, body, .. } = &kinds[1] else {
            panic!("{:?}", kinds[1]);
        };
        assert!(is_name(cond, "x") && empty(body));
        let ExprKind::Match { expr, arms } = &kinds[2] else {
            panic!("{:?}", kinds[2]);
        };
        assert!(is_name(expr, "x") && arms.is_empty());
        let ExprKind::If { else_block, .. } = &kinds[3] else {
            panic!("{:?}", kinds[3]);
        };
        let nested = &else_block.tail.as_ref().expect("else if").kind;
        let ExprKind::If {
            cond, then_block, ..
        } = nested
        else {
            panic!("{nested:?}");
        };
        assert!(is_name(cond, "y") && empty(then_block));

        // Operands, `for`, `if let`, `while let` and contracts.
        for src in [
            "fn f() -> Int { if a && x {} if !x {} if a == x {} if p.x {} if E::V {} 0 }",
            "fn f() -> Int { for i in xs {} for i in 0..n {} for _ in xs {} 0 }",
            "fn f() -> Int { if let Some(a) = x {} while let Some(a) = x {} 0 }",
            "fn f(x: Bool) -> () requires x {}",
            "fn f(x: Bool) -> () requires x ensures x {} fn g() -> Int { 0 }",
        ] {
            assert_eq!(error_codes(src), Vec::<String>::new(), "{src}");
            let (program, _) = parse(src, "test.aic");
            assert!(!format!("{program:?}").contains("StructInit"), "{src}");
        }
    }

    #[test]
    fn struct_literals_in_and_around_heads() {
        let literals = |src: &str| {
            let (program, diagnostics) = parse(src, "test.aic");
            assert!(diagnostics.is_empty(), "{src}\n{diagnostics:#?}");
            format!("{program:?}").matches("StructInit").count()
        };
        for (src, count) in [
            // Outside a head.
            ("fn f() -> Int { let a = x {}; g(x {}); x {} }", 3),
            // In brackets inside a head.
            (
                "fn f() -> Int { if (x {}).on {} if c(x {}) {} if [x {}][0].on {} 0 }",
                3,
            ),
            (
                "fn f() -> Int { for i in (x {}) {} if let P { .. } = (x {}) {} 0 }",
                2,
            ),
            // With fields, the braces cannot be a block.
            ("fn f() -> Int { if x { a: y {} } == z {} 0 }", 2),
            // Arms and blocks inside a head.
            (
                "fn f() -> Int { if match k { 1 if g(x {}) => x {}, _ => { x {} } }.on {} 0 }",
                3,
            ),
            (
                "fn f() -> Int { for i in if c { x { a: 1 }.items } else { x {}.items } {} 0 }",
                2,
            ),
            // No block follows a struct invariant.
            (
                "struct S { a: Int } invariant a == x {}.a fn f() -> Int { 0 }",
                1,
            ),
        ] {
            assert_eq!(literals(src), count, "{src}");
        }
        // Without parentheses the braces are the block now.
        for src in [
            "fn f() -> Int { if x {}.on { 1 } else { 0 } }",
            "fn f() -> Int { match x {} { _ => 1 } }",
        ] {
            assert!(!error_codes(src).is_empty(), "{src}");
        }
    }

    #[test]
    fn a_struct_literal_in_a_head_gets_its_parentheses() {
        for (src, literal) in [
            ("for t in U { tags: [1] }.tags { }", "U { tags: [1] }"),
            ("for t in m.U { tags: [1] }.tags { }", "m.U { tags: [1] }"),
            ("if let Some(x) = U { a: 1 }.a { }", "U { a: 1 }"),
            ("while let Some(x) = U { a: 1 }.a { }", "U { a: 1 }"),
            ("match E::V { a: 1 } { _ => 1 }", "E::V { a: 1 }"),
        ] {
            let src = format!("fn f() -> Int {{ {src}; 0 }}\n");
            let (_, diagnostics) = parse(&src, "test.aic");
            let codes: Vec<_> = diagnostics.iter().map(|it| it.code.as_str()).collect();
            assert_eq!(codes, ["E1377"], "{src}\n{diagnostics:#?}");
            let mut fixed = src.clone();
            for fix in diagnostics[0].suggested_fixes.iter().rev() {
                let place = fix.start.expect("start")..fix.end.expect("end");
                fixed.replace_range(place, fix.replacement.as_deref().expect("text"));
            }
            assert_eq!(fixed, src.replace(literal, &format!("({literal})")));
            assert_eq!(error_codes(&fixed), [""; 0], "{fixed}");
        }
        // These are blocks, and a struct literal inside of brackets.
        for src in [
            "for t in u {} u.b",
            "for t in u {}.b; 0",
            "if u {} u.b",
            "for t in f(U { a: 1 }) { }; 0",
            "if u == U { a: 1 } { }; 0",
        ] {
            let src = format!("fn f() -> Int {{ {src} }}\n");
            assert_eq!(error_codes(&src), [""; 0], "{src}");
        }
    }
}
