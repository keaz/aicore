//! What the functions of `std` that are written in C do with the length of a list, a text
//! and bytes, when the walk asks about all places.
//!
//! The walk reads the other functions of `std` in their source, so only the intrinsic
//! functions have a rule here. Each rule says what the function does with *all* arguments:
//! `vec.insert` with an index outside of the list gives the list without a change, so the
//! result has one more element only where the index is inside.
//!
//! The indexes of a text count characters, and its length counts bytes. How many characters a
//! text has is a value of its own, which is not more than the length. `char.chars` gives
//! a list with this length, so it is `s.char_count()` too, and `s[i]` and
//! `string.char_at` find each of the characters.

use super::{Known, Sum, Walk, Way, LEN};
use crate::const_eval::IntKind;
use crate::ir;

/// How many characters a text has. No field has such a name.
const CHARACTERS: &str = "$characters";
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
            let count = Known::Int(Sum::number(text.chars().count() as i128), None);
            self.parts.insert(atom, CHARACTERS, count);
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
        let Known::Data(atom) = value else {
            return None;
        };
        if !self.is_text(value) {
            return None;
        }
        let count = match self.parts.get(*atom, CHARACTERS) {
            Some(count) => number(Some(count))?,
            None => {
                let count = Sum::atom(self.atom(None));
                let known = Known::Int(count.clone(), None);
                self.parts.insert(*atom, CHARACTERS, known);
                count
            }
        };
        let length = self.length_of(way, Some(value))?;
        let rest = minus(&length, &count);
        way.facts.add_all([Some(count.clone()), rest]);
        Some(count)
    }

    /// The element at an index was there: adds that the index is inside of the list.
    pub(super) fn was_inside(&mut self, way: &mut Way, index: Option<&Known>, length: &Sum) {
        if let Some(index) = number(index).filter(|_| self.talk.is_some()) {
            let below = below(&index, length);
            way.facts.add_all([Some(index), below]);
        }
    }

    /// Whether all of `sums` are at least 0.
    fn are_true<const N: usize>(&self, way: &Way, sums: [Option<Sum>; N]) -> bool {
        let is_true = |sum: Option<Sum>| sum.is_some_and(|it| way.facts.prove(&it, &self.effort));
        sums.into_iter().all(is_true)
    }

    /// The result of the intrinsic function `callee`, when it has a rule. `ty` is the type of
    /// the result.
    pub(super) fn by_rule(
        &mut self,
        way: &mut Way,
        callee: &ir::Function,
        values: &[Known],
        ty: &str,
    ) -> Option<Known> {
        self.talk.as_ref()?;
        let name = callee.name.strip_prefix("aic_")?;
        let name = name.strip_suffix("_intrinsic")?;
        let length = self.length_of(way, values.first());
        // A list with other elements in it keeps its type, which the walk can know better.
        let first_type = match values.first() {
            Some(Known::Data(atom)) => self.atoms[*atom as usize].clone(),
            _ => None,
        };
        let list = first_type.unwrap_or_default();
        let one_less = |length: &Sum| plus_number(length, -1);
        Some(match name {
            "vec_new" | "vec_new_with_capacity" => self.with_length(ty, Some(Sum::number(0))),
            "vec_of" => self.with_length(ty, Some(Sum::number(1))),
            "vec_clear" => self.with_length(&list, Some(Sum::number(0))),
            "vec_push" => self.with_length(&list, plus_number(&length?, 1)),
            "vec_set" | "vec_reverse" | "vec_reserve" | "vec_shrink_to_fit" => {
                self.with_length(&list, length)
            }
            "vec_append" => {
                let sum = length?.plus(1, &self.length_of(way, values.get(1))?);
                self.with_length(&list, sum)
            }
            "vec_pop" => {
                let length = length?;
                match self.are_true(way, [one_less(&length)]) {
                    true => self.with_length(&list, one_less(&length)),
                    false => {
                        let low = one_less(&length);
                        self.with_limits(way, &list, low, Some(length))
                    }
                }
            }
            "vec_insert" => {
                let length = length?;
                let more = plus_number(&length, 1);
                let index = number(values.get(1));
                let rest = index.as_ref().and_then(|index| minus(&length, index));
                match self.are_true(way, [index, rest]) {
                    true => self.with_length(&list, more),
                    false => self.with_limits(way, &list, Some(length), more),
                }
            }
            "vec_remove_at" => self.without_element(way, &list, &length?, values.get(1)),
            "vec_take" | "vec_swap_remove" => {
                let length = length?;
                let index = number(values.get(1));
                let rest = self.without_element(way, &list, &length, values.get(1));
                let (_, parts) = super::types::split(ty);
                let taken = self.any(way, parts.first().copied());
                if let (Known::Data(atom), Some(index)) = (&taken, index) {
                    let now = self.length_of(way, Some(&rest));
                    let is_less = now.and_then(|now| below(&now, &length));
                    let is_inside = below(&index, &length);
                    self.promise(*atom, "Some", [is_less, Some(index), is_inside]);
                }
                self.tuple(vec![taken, rest])
            }
            "vec_try_reserve" => {
                let status = self.any(way, Some("Int"));
                let list = self.with_length(&list, length);
                self.tuple(vec![status, list])
            }
            "vec_slice" | "string_byte_substring" => {
                let list = if name == "vec_slice" { &list } else { ty };
                self.slice(way, list, &length?, [values.get(1), values.get(2)])
            }
            "string_trim" | "string_trim_start" | "string_trim_end" | "string_substring" => {
                self.with_limits(way, ty, None, length)
            }
            "char_chars" => {
                let count = self.characters(way, values.first()?);
                self.with_length(ty, count)
            }
            "bytes_from_byte_values" | "bytes_to_byte_values" => self.with_length(ty, length),
            "string_split" => self.with_limits(way, ty, Some(Sum::number(1)), None),
            "string_split_first" => {
                let parts = self.with_length("Vec[String]", Some(Sum::number(2)));
                self.option(way, ty, Some(parts), [])
            }
            "vec_get" => {
                let length = length?;
                self.element(way, ty, number(values.get(1))?, &length)
            }
            "string_char_at" => {
                let count = self.characters(way, values.first()?)?;
                self.element(way, ty, number(values.get(1))?, &count)
            }
            "vec_first" | "vec_last" => self.element(way, ty, Sum::number(0), &length?),
            "vec_index_of" | "bytes_find_byte" => {
                let found = self.any(way, Some("Int"));
                let index = number(Some(&found))?;
                let is_inside = below(&index, &length?);
                self.option(way, ty, Some(found), [Some(index), is_inside])
            }
            "string_index_of" | "string_last_index_of" => {
                let found = self.any(way, Some("Int"));
                let index = number(Some(&found))?;
                let rest = minus(&length?, &index);
                let needle = self.length_of(way, values.get(1));
                let rest = rest.zip(needle).and_then(|(rest, it)| minus(&rest, &it));
                self.option(way, ty, Some(found), [Some(index), rest])
            }
            _ => return None,
        })
    }

    /// Any value of the enum `Option`. `Some` has the value `inner`, and there all of
    /// `facts` are at least 0.
    fn option<const N: usize>(
        &mut self,
        way: &mut Way,
        ty: &str,
        inner: Option<Known>,
        facts: [Option<Sum>; N],
    ) -> Known {
        let made = self.any(way, Some(ty));
        if let Known::Data(atom) = &made {
            if let Some(inner) = inner {
                self.set_inside(*atom, "Some", inner);
            }
            self.promise(*atom, "Some", facts);
        }
        made
    }

    /// `Some` with the element at `index`, which is there when the index is inside.
    fn element(&mut self, way: &mut Way, ty: &str, index: Sum, length: &Sum) -> Known {
        let is_inside = below(&index, length);
        let is_there = self.are_true(way, [Some(index.clone()), is_inside.clone()]);
        let made = self.option(way, ty, None, [Some(index), is_inside]);
        if let (Known::Data(atom), true) = (&made, is_there) {
            self.set_variant(*atom, "Some", None);
        }
        made
    }

    /// The list after one element was taken out, if there is one at the index.
    fn without_element(
        &mut self,
        way: &mut Way,
        ty: &str,
        length: &Sum,
        index: Option<&Known>,
    ) -> Known {
        let index = number(index);
        let is_inside = index.as_ref().and_then(|index| below(index, length));
        let less = plus_number(length, -1);
        match self.are_true(way, [index, is_inside]) {
            true => self.with_length(ty, less),
            false => self.with_limits(way, ty, less, Some(length.clone())),
        }
    }

    /// The part between two indexes. An index outside becomes the nearest one inside.
    fn slice(&mut self, way: &mut Way, ty: &str, length: &Sum, ends: [Option<&Known>; 2]) -> Known {
        let [start, end] = ends.map(number);
        let count = end.as_ref().zip(start.as_ref());
        let count = count.and_then(|(end, start)| minus(end, start));
        let rest = end.as_ref().and_then(|end| minus(length, end));
        if !self.are_true(way, [start, count.clone()]) {
            return self.with_limits(way, ty, None, Some(length.clone()));
        }
        if self.are_true(way, [rest]) {
            return self.with_length(ty, count);
        }
        let part = self.with_limits(way, ty, None, Some(length.clone()));
        if let Some(own) = self.length_of(way, Some(&part)) {
            let below = count.and_then(|count| minus(&count, &own));
            way.facts.add_all([below]);
        }
        part
    }
}
