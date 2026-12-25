//! Positions in a file that a tool made from a file of the user, such as the program of
//! a test. The message of a panic has the position in the file of the user.

use std::collections::BTreeSet;
use std::ops::Range;

use super::{FnCtx, Generator, SourceMap};
use crate::ir;
use crate::span::Span;

/// A text with parts of another one, and with new text between and after them.
#[derive(Debug, Clone, Default)]
pub(crate) struct EditedSource {
    pub(crate) text: String,
    original: String,
    /// Where each piece of `text` starts, and what is there. The last piece ends with
    /// `own_text`.
    pieces: Vec<(usize, Piece)>,
    /// The end of the pieces. What comes after it has no position in `original`.
    own_text: usize,
    /// The functions with a start in this part of `text` report the position of their
    /// call.
    helpers: Range<usize>,
}

#[derive(Debug, Clone, Copy)]
enum Piece {
    /// The text of the original from this offset on.
    Copy(usize),
    /// New text for the original at this offset.
    New(usize),
}

impl EditedSource {
    /// `original` with the texts of `edits` in the place of their ranges. The edits are
    /// in order and do not overlap.
    pub(crate) fn new(original: &str, edits: &[(Range<usize>, &str)]) -> Self {
        let mut edited = Self {
            original: original.to_string(),
            ..Self::default()
        };
        let mut copied = 0;
        for (range, text) in edits {
            edited.push(Piece::Copy(copied), &original[copied..range.start]);
            edited.push(Piece::New(range.start), text);
            copied = range.end;
        }
        edited.push(Piece::Copy(copied), &original[copied..]);
        edited.own_text = edited.text.len();
        edited
    }

    fn push(&mut self, piece: Piece, text: &str) {
        self.pieces.push((self.text.len(), piece));
        self.text.push_str(text);
    }

    /// Adds functions that report the position of their call when they panic.
    pub(crate) fn push_helpers<'t>(&mut self, functions: impl Iterator<Item = &'t str>) {
        let start = self.text.len();
        self.text.extend(functions);
        self.helpers = start..self.text.len();
    }

    /// The offset in the original of the text at `offset`.
    pub(crate) fn original_offset(&self, offset: usize) -> Option<usize> {
        if offset >= self.own_text {
            return None;
        }
        let next = self.pieces.partition_point(|(start, _)| *start <= offset);
        let (start, piece) = self.pieces.get(next.checked_sub(1)?)?;
        Some(match piece {
            Piece::Copy(original) => original + (offset - start),
            Piece::New(original) => *original,
        })
    }

    /// The line and the column in the original of the text at `offset`, or zeros.
    fn line_col(&self, lines: &SourceMap, offset: usize) -> (u64, u64) {
        let original = self.original_offset(offset);
        original.map_or((0, 0), |offset| lines.line_col(offset))
    }
}

/// The positions of the entry file, when it is an edited one.
pub(super) struct EditedPositions {
    source: EditedSource,
    lines: SourceMap,
    helpers: BTreeSet<ir::SymbolId>,
    /// The name of the helper that is generated now, and the registers with the position
    /// of its call.
    caller: Option<(String, [String; 2])>,
}

/// The line and the column of the next call of a helper.
const CALLER: &str = "@aic_test_caller";

impl Generator<'_> {
    /// The entry file has the text of `source`.
    pub(super) fn use_edited_source(&mut self, source: &EditedSource) {
        let entry = self.resolution.and_then(|it| it.entry_module.as_deref());
        let is_helper = |func: &&ir::Function| {
            let module = self.function_modules_by_symbol.get(&func.symbol);
            let is_in_entry = module.is_none_or(|it| it == entry.unwrap_or("<root>"));
            is_in_entry && source.helpers.contains(&func.span.start)
        };
        let functions = self.program.items.iter().filter_map(|item| match item {
            ir::Item::Function(func) => Some(func),
            _ => None,
        });
        let helpers: BTreeSet<_> = functions.filter(is_helper).map(|it| it.symbol).collect();
        if !helpers.is_empty() {
            self.globals.push(format!(
                "{CALLER} = internal thread_local global [2 x i64] zeroinitializer"
            ));
        }
        self.edited = Some(EditedPositions {
            lines: SourceMap::from_source(&source.original),
            source: source.clone(),
            helpers,
            caller: None,
        });
    }

    fn is_helper(&self, function: Option<ir::SymbolId>) -> bool {
        let edited = self.edited.as_ref();
        function.is_some_and(|it| edited.is_some_and(|edited| edited.helpers.contains(&it)))
    }

    /// Goes right before a call of `callee`, behind the code of its arguments: they can
    /// call a helper too.
    pub(super) fn pass_position(
        &mut self,
        callee: Option<ir::SymbolId>,
        span: Span,
        fctx: &mut FnCtx,
    ) {
        if self.is_helper(callee) {
            let (line, column) = self.span_line_col(span);
            fctx.lines.push(format!(
                "  store [2 x i64] [i64 {line}, i64 {column}], [2 x i64]* {CALLER}"
            ));
        }
    }

    /// Goes to the start of `function`. A call of a function value passes no position, so
    /// this one must not stay for it.
    pub(super) fn take_position(&mut self, function: ir::SymbolId, fctx: &mut FnCtx) {
        if !self.is_helper(Some(function)) {
            return;
        }
        let [both, line, column] = [(); 3].map(|()| self.new_temp());
        fctx.lines.extend([
            format!("  {both} = load [2 x i64], [2 x i64]* {CALLER}"),
            format!("  store [2 x i64] zeroinitializer, [2 x i64]* {CALLER}"),
            format!("  {line} = extractvalue [2 x i64] {both}, 0"),
            format!("  {column} = extractvalue [2 x i64] {both}, 1"),
        ]);
        if let Some(edited) = &mut self.edited {
            edited.caller = Some((fctx.current_fn_llvm_name.clone(), [line, column]));
        }
    }

    /// The operands for the line and the column of a panic at `span`.
    pub(super) fn panic_position(&self, span: Span, fctx: &FnCtx) -> [String; 2] {
        let caller = self.edited.as_ref().and_then(|it| it.caller.as_ref());
        if let Some((_, place)) = caller.filter(|(name, _)| *name == fctx.current_fn_llvm_name) {
            return place.clone();
        }
        let (line, column) = self.span_line_col(span);
        [line.to_string(), column.to_string()]
    }

    /// The position in the file of the user of `offset` in the entry file.
    pub(super) fn entry_line_col(&self, offset: usize) -> (u64, u64) {
        match (&self.edited, &self.source_map) {
            (Some(edited), _) => edited.source.line_col(&edited.lines, offset),
            (None, Some(lines)) => lines.line_col(offset),
            (None, None) => (0, 0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::EditedSource;
    use crate::codegen::SourceMap;

    #[test]
    fn positions_are_the_ones_of_the_original() {
        let original = "one two\nthree four\n";
        let mut edited =
            EditedSource::new(original, &[(0..0, "zero "), (4..7, "2"), (13..13, "+")]);
        assert_eq!(edited.text, "zero one 2\nthree+ four\n");
        edited.push_helpers(["help\n"].into_iter());
        edited.text.push_str("main\n");
        let lines = SourceMap::from_source(original);
        let position = |text: &str| {
            let offset = edited.text.find(text).expect("text");
            edited.line_col(&lines, offset)
        };
        for (text, expected) in [
            ("zero", (1, 1)),
            ("one", (1, 1)),
            ("ne", (1, 2)),
            ("2", (1, 5)),
            ("\n", (1, 8)),
            ("three", (2, 1)),
            ("+", (2, 6)),
            ("four", (2, 7)),
            ("help", (0, 0)),
            ("main", (0, 0)),
        ] {
            assert_eq!(position(text), expected, "{text:?}");
        }
    }
}
