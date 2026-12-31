//! The lengths of lists and texts, when the walk asks about all places.
//!
//! Here is only what the language itself says: how long a literal, an interpolated text and
//! `a + b` are, that a length is not negative, and that no program has more memory than
//! [`MOST_BYTES`]. What a function of `std` does with a length is in its `ensures` clauses,
//! see [`promises`](super::promises).
//!
//! # The two measures of a text
//!
//! The length of a text counts bytes, and the indexes of `text[i]` count characters. No code
//! in Liyana can say what they are, so two functions in C define them: [`LENGTH`] gives the
//! first one, and [`CHARACTERS`] the list with the second one as its length. **These are the
//! only two functions of `std` that the proofs know by name**, and `Walk::measured` is the
//! only place that uses the names. They stay for two reasons:
//!
//! - A clause needs a word for each measure before it can say something about it. A clause at
//!   these two functions could only say that a measure is itself.
//! - `text[i]` is a part of the language, and it needs the second measure in a program that
//!   does not import `std.char`.
//!
//! One fact connects them: a text has at most as many characters as bytes. A byte that is no
//! UTF-8 is one character, so this is also right for a broken text. The fact is in
//! `Walk::list_of_characters`, because a clause for it would need `std.string` in `std.char`,
//! and `std.string` imports `std.char`. `tests/std_clause_tests.rs` checks it.

use super::{Known, Sum, Walk, Way, LEN};
use crate::const_eval::IntKind;
use crate::ir;

/// Gives the length of a text in bytes.
const LENGTH: &str = "aic_string_len_intrinsic";
/// Gives the characters of a text. The part of a text with this list has the same name.
const CHARACTERS: &str = "aic_char_chars_intrinsic";
const LIST_OF_CHARACTERS: &str = "Vec[Char]";
const TEXT: &str = "String";
/// No program has so many bytes of memory. 64-bit processors give it fewer addresses.
const MOST_BYTES: i128 = 1 << 56;

fn minus(a: &Sum, b: &Sum) -> Option<Sum> {
    a.plus(-1, b)
}

fn plus_number(sum: &Sum, number: i128) -> Option<Sum> {
    sum.plus(1, &Sum::number(number))
}

/// `length - index - 1`, which is not negative for an index below the length.
fn below(index: &Sum, length: &Sum) -> Option<Sum> {
    plus_number(&minus(length, index)?, -1)
}

fn number(value: Option<&Known>) -> Option<Sum> {
    match value {
        Some(Known::Int(sum, _)) => Some(sum.clone()),
        _ => None,
    }
}

impl<'p> Walk<'p, '_> {
    fn is_text(&self, value: &Known) -> bool {
        matches!(value, Known::Data(atom) if self.atoms[*atom as usize].as_deref() == Some(TEXT))
    }

    /// The length of a list or of a text.
    fn length_of(&mut self, way: &mut Way, value: Option<&Known>) -> Option<Sum> {
        let Known::Data(atom) = value? else {
            return None;
        };
        if !self.has_length(*atom) {
            return None;
        }
        number(Some(&self.part(way, value?, LEN)))
    }

    /// Adds that `length` is the length of a list or a text of the type `ty`: it is not
    /// negative, and each element needs memory.
    pub(super) fn limit_length(&mut self, way: &mut Way, ty: &str, length: &Sum) {
        way.facts.add(length.clone());
        let Some(talk) = &mut self.talk else {
            return;
        };
        let scope = self.scope;
        let has_limit = talk.limited.entry(ty.to_string()).or_insert_with(|| {
            let (name, elements) = super::types::split(ty);
            name == TEXT || elements.iter().all(|it| scope.needs_memory(it))
        });
        if *has_limit {
            way.facts.add_all([minus(&Sum::number(MOST_BYTES), length)]);
        }
    }

    /// A new list or text with the length `length`.
    fn with_length(&mut self, ty: &str, length: Option<Sum>) -> Known {
        let made = self.atom(Some(ty));
        if let Some(length) = length {
            let length = Known::Int(length, IntKind::from_type_name("Int"));
            self.parts.insert(made, LEN, length);
        }
        Known::Data(made)
    }

    /// A new list or text with a length between two others.
    fn with_limits(
        &mut self,
        way: &mut Way,
        ty: &str,
        low: Option<Sum>,
        high: Option<Sum>,
    ) -> Known {
        let made = self.with_length(ty, None);
        if let Some(length) = self.length_of(way, Some(&made)) {
            let above = low.and_then(|low| minus(&length, &low));
            let below = high.and_then(|high| minus(&high, &length));
            way.facts.add_all([above, below]);
        }
        made
    }

    pub(super) fn text(&mut self, text: &str) -> Known {
        let made = self.with_length(TEXT, Some(Sum::number(text.len() as i128)));
        if let Known::Data(atom) = made {
            let count = Sum::number(text.chars().count() as i128);
            let characters = self.with_length(LIST_OF_CHARACTERS, Some(count));
            self.parts.insert(atom, CHARACTERS, characters);
        }
        made
    }

    /// The text that `left + right` makes, when both are texts.
    pub(super) fn joined_texts(
        &mut self,
        way: &mut Way,
        left: &Known,
        right: &Known,
    ) -> Option<Known> {
        if self.talk.is_none() || !self.is_text(left) || !self.is_text(right) {
            return None;
        }
        Some(self.text_of(way, 0, &[left.clone(), right.clone()]))
    }

    /// The text of `bytes` bytes and of `parts`. A part that is no text is the text of a
    /// value, which has any length.
    pub(super) fn text_of(&mut self, way: &mut Way, bytes: usize, parts: &[Known]) -> Known {
        let mut length = Some(Sum::number(bytes as i128));
        let mut is_exact = true;
        for part in parts {
            match self.is_text(part) {
                true => {
                    let more = self.length_of(way, Some(part));
                    length = length.zip(more).and_then(|(sum, more)| sum.plus(1, &more));
                }
                false => is_exact = false,
            }
        }
        match is_exact {
            true => self.with_length(TEXT, length),
            false => self.with_limits(way, TEXT, length, None),
        }
    }

    /// How many characters the text `value` has.
    pub(super) fn characters(&mut self, way: &mut Way, value: &Known) -> Option<Sum> {
        let characters = self.list_of_characters(way, value)?;
        self.length_of(way, Some(&characters))
    }

    /// The list with the characters of `text`, the same one each time. It has at most as many
    /// elements as the text has bytes.
    fn list_of_characters(&mut self, way: &mut Way, text: &Known) -> Option<Known> {
        let (Known::Data(atom), true) = (text, self.is_text(text)) else {
            return None;
        };
        let known = self.parts.get(*atom, CHARACTERS).cloned();
        let characters = known.unwrap_or_else(|| {
            let characters = self.with_length(LIST_OF_CHARACTERS, None);
            self.parts.insert(*atom, CHARACTERS, characters.clone());
            characters
        });
        let count = self.length_of(way, Some(&characters));
        let bytes = self.length_of(way, Some(text));
        let rest = count.zip(bytes);
        way.facts
            .add_all([rest.and_then(|(count, bytes)| minus(&bytes, &count))]);
        Some(characters)
    }

    /// The result of `callee`, when it is one of the two functions that define the measures of
    /// a text.
    pub(super) fn measured(
        &mut self,
        way: &mut Way,
        callee: &ir::Function,
        values: &[Known],
    ) -> Option<Known> {
        if !callee.is_intrinsic {
            return None;
        }
        let text = values.first().unwrap_or(&Known::Nothing);
        match callee.name.as_str() {
            LENGTH => Some(self.part(way, text, LEN)),
            CHARACTERS if self.talk.is_some() && self.believes(callee) => {
                self.list_of_characters(way, text)
            }
            _ => None,
        }
    }

    /// The element at an index was there: adds that the index is inside of the list.
    pub(super) fn was_inside(&mut self, way: &mut Way, index: Option<&Known>, length: &Sum) {
        if let Some(index) = number(index).filter(|_| self.talk.is_some()) {
            let below = below(&index, length);
            way.facts.add_all([Some(index), below]);
        }
    }
}
