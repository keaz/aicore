//! The expressions, statements and blocks of the source files, by the place that the
//! debug information names. A place is the start of an expression or a statement, or
//! the last brace of a block.

use std::collections::{BTreeMap, BTreeSet};

use super::events::Origin;
use super::llvm::Place;
use crate::driver::FrontendOutput;
use crate::ir;
use crate::package_loader::{source_text, Sources};
use crate::parser::is_destructured_temporary;
use crate::span::Span;
use crate::type_names::written;

type Range = (usize, usize);

/// The files of a program.
#[derive(Default)]
pub struct Places {
    pub files: BTreeMap<String, FilePlaces>,
}

/// Where the lines of a text start.
#[derive(Default)]
pub struct Lines {
    text: String,
    starts: Vec<usize>,
}

impl Lines {
    pub fn read(file: &str, sources: &Sources) -> Self {
        let text = source_text(sources, file).unwrap_or_default();
        let breaks = text.match_indices('\n').map(|(at, _)| at + 1);
        Self {
            starts: std::iter::once(0).chain(breaks).collect(),
            text,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Debug information counts bytes in a line, not characters.
    pub fn offset(&self, place: Place) -> usize {
        let start = self.starts.get(place.0 - 1).copied();
        start.unwrap_or(self.text.len()) + place.1 - 1
    }

    pub fn place(&self, offset: usize) -> Place {
        let line = self.starts.partition_point(|start| *start <= offset);
        (line, offset - self.starts[line - 1] + 1)
    }

    /// The word at `offset` when an expression with its own form starts there.
    fn keyword(&self, offset: usize) -> Option<&str> {
        let mut rest = self.text.get(offset..)?;
        // `'outer: for order in orders`
        if rest.starts_with('\'') {
            rest = rest.split_once(':')?.1.trim_start();
        }
        let end = rest.find(|it: char| !it.is_alphanumeric() && it != '_')?;
        let word = &rest[..end];
        matches!(word, "for" | "while" | "loop" | "if" | "match" | "let").then_some(word)
    }

    /// Whether `span` is a list such as `[1, 2]`.
    fn is_list(&self, span: Span) -> bool {
        let text = self.text.get(span.start..span.end).unwrap_or_default();
        text.starts_with('[') && text.ends_with(']')
    }

    /// The line and the column as an editor counts them, in characters.
    pub fn position(&self, offset: usize) -> (usize, usize) {
        let (line, column) = self.place(offset);
        let before = self.text.get(offset + 1 - column..offset);
        (line, before.map_or(column, |text| text.chars().count() + 1))
    }
}

pub struct FilePlaces {
    pub lines: Lines,
    /// The expressions and statements, each with what it is: `call:vec.push`.
    nodes: BTreeMap<Range, String>,
    blocks: BTreeSet<Range>,
}

impl Places {
    pub fn read(front: &FrontendOutput, sources: &Sources) -> Self {
        let mut items: BTreeMap<String, Vec<ir::Item>> = BTreeMap::new();
        for (at, item) in front.ir.items.iter().enumerate() {
            let file = front.file_of_item(at).to_string();
            items.entry(file).or_default().push(item.clone());
        }
        let empty = ir::Program {
            items: Vec::new(),
            ..front.ir.clone()
        };
        let files = items.into_iter().map(|(file, items)| {
            let program = ir::Program {
                items,
                ..empty.clone()
            };
            let places = FilePlaces::new(Lines::read(&file, sources), program);
            (file, places)
        });
        Self {
            files: files.collect(),
        }
    }
}

impl FilePlaces {
    fn new(lines: Lines, mut program: ir::Program) -> Self {
        let mut nodes: BTreeMap<Range, String> = BTreeMap::new();
        let mut blocks = BTreeSet::new();
        // The parser writes `for`, `while let`, `if let`, `let .. else`, `list[0]` and
        // `[1, 2]` with other expressions. The name of a place is what the source has.
        let mut insert = |span: Span, kind: String| {
            let kind = match lines.keyword(span.start) {
                Some(word @ ("for" | "while")) => word.to_string(),
                Some(word) if matches!(&*kind, "if" | "match" | "loop") => word.to_string(),
                _ if kind != INDEX && lines.is_list(span) => "list".to_string(),
                _ => kind,
            };
            let node = nodes.entry((span.start, span.end)).or_default();
            // `list.len()` is a call of `std.vec.vec_len`, and all names in it have the span
            // of the call. The module says more than `std`.
            let module = node.strip_prefix("field:").filter(|_| kind == "name:std");
            if let Some(module) = module {
                *node = format!("name:{module}");
            } else if node != INDEX {
                *node = kind;
            }
        };
        ir::visit_exprs_mut(&mut program, &mut |expr| insert(expr.span, kind_of(expr)));
        ir::visit_blocks_mut(&mut program, &mut |block| {
            blocks.insert((block.span.start, block.span.end));
            for stmt in &block.stmts {
                let kind = match stmt {
                    ir::Stmt::Let { name, .. } if is_destructured_temporary(name) => {
                        "let".to_string()
                    }
                    ir::Stmt::Let { name, .. } => format!("let:{name}"),
                    ir::Stmt::Assign { target, .. } => format!("assign:{target}"),
                    ir::Stmt::Return { .. } => "return".to_string(),
                    ir::Stmt::Assert { .. } => "assert".to_string(),
                    ir::Stmt::Expr { expr, .. } => kind_of(expr),
                };
                insert(stmt.span(), kind);
            }
        });
        Self {
            lines,
            nodes,
            blocks,
        }
    }

    /// What starts at `offset`: the longest expression or statement, with its end.
    pub fn node_at(&self, offset: usize) -> Option<(usize, &str)> {
        let mut starting = self.nodes.range((offset, 0)..=(offset, usize::MAX));
        let ((_, end), kind) = starting.next_back()?;
        Some((*end, kind))
    }

    /// The origin of an event that the generated code has at `offset`. `None` when
    /// nothing of the source is there.
    pub fn origin_at(&self, offset: usize, origin: Origin) -> Option<Origin> {
        if origin != Origin::Source || self.node_at(offset).is_some() {
            return Some(origin);
        }
        if self.blocks.iter().any(|(_, end)| *end == offset + 1) {
            return Some(Origin::ScopeEnd);
        }
        let is_start = self.blocks.iter().any(|(start, _)| *start == offset);
        is_start.then_some(Origin::Entry)
    }

    /// The place in `places` that a decision about the value at `span` was lowered to:
    /// the smallest expression or statement around it, where the value is read, or the
    /// end of the block with it as the result.
    pub fn place_of_decision(&self, span: Span, places: &BTreeSet<usize>) -> Option<usize> {
        let is_around = |start: usize| {
            self.nodes
                .range((start, 0)..=(start, usize::MAX))
                .any(|((_, end), _)| start <= span.start && span.end <= *end)
        };
        let around = places.iter().rev().find(|start| is_around(**start));
        let inside = || places.range(span.start..span.end).next();
        let at_end = || {
            let around = self.blocks.iter();
            let around = around.filter(|(start, end)| *start <= span.start && span.end <= *end);
            let (_, end) = around.min_by_key(|(start, end)| end - start)?;
            places.get(&(end - 1))
        };
        around.or_else(inside).or_else(at_end).copied()
    }
}

/// The name of `list[0]`.
const INDEX: &str = "index";

/// What an expression is, with the name that it uses. This is a part of the keys in the
/// ownership report, so it does not depend on the position.
fn kind_of(expr: &ir::Expr) -> String {
    use ir::ExprKind::*;
    let named = |kind: &str, name: &str| format!("{kind}:{}", written(name));
    match &expr.kind {
        Call { callee, .. } => match &callee.kind {
            Var(name) => named("call", name),
            FieldAccess { base, field } => match &base.kind {
                Var(name) => named("call", &format!("{name}.{field}")),
                _ => named("call", field),
            },
            _ => "call".to_string(),
        },
        StructInit { name, .. } => named("struct", name),
        FieldAccess { field, .. } => named("field", field),
        // What the parser calls for something with a form of its own: `$range`.
        Var(name) if name.starts_with('$') => match name.contains(INDEX) {
            true => INDEX.to_string(),
            false => name[1..].to_string(),
        },
        // The value of `let (a, b) = pair`. Its name has a number that counts the
        // patterns of the file.
        Var(name) if is_destructured_temporary(name) => "pattern".to_string(),
        Var(name) => named("name", name),
        Closure { .. } => "closure".to_string(),
        TemplateLiteral { .. } => "template".to_string(),
        Binary { op, .. } => format!("operator:{op:?}").to_lowercase(),
        Unary { op, .. } => format!("operator:{op:?}").to_lowercase(),
        Int(..) | Float(..) | Bool(_) | Char(_) | String(_) | Unit => "literal".to_string(),
        If { .. } => "if".to_string(),
        While { .. } => "while".to_string(),
        Loop { .. } => "loop".to_string(),
        Break { .. } => "break".to_string(),
        Continue { .. } => "continue".to_string(),
        Return { .. } => "return".to_string(),
        Match { .. } => "match".to_string(),
        Borrow { .. } => "borrow".to_string(),
        Await { .. } => "await".to_string(),
        Try { .. } => "try".to_string(),
        UnsafeBlock { .. } => "unsafe".to_string(),
        Block { .. } => "block".to_string(),
    }
}
