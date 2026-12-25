//! Positions in a file that a tool made from a file of the user, such as the program of
//! a test. The message of a panic has the position in the file of the user.

use std::ops::Range;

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
    /// The functions with a start in this part of `text` name the place of their call.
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

    /// Adds functions that name the place of their call when they panic.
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

    pub(super) fn original(&self) -> &str {
        &self.original
    }

    /// Whether the function that starts at `offset` is one of [`Self::push_helpers`].
    pub(super) fn is_helper(&self, offset: usize) -> bool {
        self.helpers.contains(&offset)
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
            edited
                .original_offset(offset)
                .map(|offset| lines.line_col(offset))
        };
        for (text, expected) in [
            ("zero", Some((1, 1))),
            ("one", Some((1, 1))),
            ("ne", Some((1, 2))),
            ("2", Some((1, 5))),
            ("\n", Some((1, 8))),
            ("three", Some((2, 1))),
            ("+", Some((2, 6))),
            ("four", Some((2, 7))),
            ("help", None),
            ("main", None),
        ] {
            assert_eq!(position(text), expected, "{text:?}");
        }
    }
}
