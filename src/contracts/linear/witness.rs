//! Numbers that make facts true.
//!
//! Most proofs of a walk fail. With numbers that make all facts true and the wanted sum
//! negative, this takes much less time than with a combination of the facts. Such numbers
//! exist only when the facts say nothing about the sum, so the answers stay the same.

use super::{Atom, Sum};

/// So many times, facts that became wrong are made true again. Then the proof goes on without
/// numbers.
const MAX_LOOKS: usize = 5;

/// A value for each atom.
///
/// All values start with 0, and the wrong facts make them larger. A fact such as `5 - a >= 0`
/// makes all others larger instead, by `below`. When each fact compares two values, or one
/// with a number, this finds the smallest values if there are some.
#[derive(Debug, Clone, Default)]
pub(super) struct Witness {
    /// The atoms with another value than `-below`, in their order, and how far they are above.
    above: Vec<(Atom, i128)>,
    below: i128,
}

impl Witness {
    fn value(&self, atom: Atom) -> Option<i128> {
        let place = self.above.binary_search_by_key(&atom, |(atom, _)| *atom);
        let above = place.map_or(0, |place| self.above[place].1);
        above.checked_sub(self.below)
    }

    /// The number that `sum` is.
    pub(super) fn number_of(&self, sum: &Sum) -> Option<i128> {
        let mut factors = sum.factors.iter();
        factors.try_fold(sum.number, |all, (atom, factor)| {
            let value = self.value(*atom)?;
            all.checked_add(match factor {
                1 => value,
                -1 => value.checked_neg()?,
                _ => value.checked_mul(*factor)?,
            })
        })
    }

    /// Whether `fact` is true: the sum is at least 0, or it is not 0.
    pub(super) fn fulfills(&self, fact: (&Sum, bool)) -> bool {
        self.missing(fact) == Some(0)
    }

    /// How much larger the sum of a fact has to be. `None` when its number is too large.
    fn missing(&self, (sum, is_not_zero): (&Sum, bool)) -> Option<u128> {
        let number = self.number_of(sum)?;
        Some(match is_not_zero {
            true => u128::from(number == 0),
            false => number.min(0).unsigned_abs(),
        })
    }

    /// Changes the values until all facts are true. Before, all but the `new` ones are true.
    /// `false` can also mean that this takes too long.
    pub(super) fn fulfill<'f>(
        &mut self,
        new: impl Iterator<Item = (&'f Sum, bool)> + Clone,
        others: impl Iterator<Item = (&'f Sum, bool)> + Clone,
    ) -> bool {
        // Only a fact with a changed value can be wrong now.
        let mut before = Changed::default();
        let mut changed = Changed::default();
        for fact in new.clone() {
            if self.correct(fact, 0, &mut changed).is_none() {
                return false;
            }
        }
        for look in 1..=MAX_LOOKS {
            if changed.is_empty() {
                return true;
            }
            std::mem::swap(&mut before, &mut changed);
            changed.clear();
            for fact in new.clone().chain(others.clone()) {
                let is_same = !before.has_one_of(fact.0) && !changed.has_one_of(fact.0);
                if !is_same && self.correct(fact, look, &mut changed).is_none() {
                    return false;
                }
            }
        }
        changed.is_empty()
    }

    /// Makes a wrong fact true. One with more than one way to do this takes another one in
    /// each look.
    fn correct(&mut self, fact: (&Sum, bool), look: usize, changed: &mut Changed) -> Option<()> {
        let missing = self.missing(fact)?;
        if missing == 0 {
            return Some(());
        }
        let factors = fact.0.factors.iter();
        let positive = factors.clone().filter(|(_, factor)| *factor > 0);
        let of_below = factors.map(|(_, factor)| factor).sum::<i128>();
        let of_below = of_below.checked_neg()?;
        let ways = positive.clone().count() + usize::from(of_below > 0);
        let mut chosen = positive.skip(look.checked_rem(ways)?);
        let (value, factor) = match chosen.next() {
            Some((atom, factor)) => {
                changed.atoms.push(*atom);
                let place = self.above.binary_search_by_key(atom, |(atom, _)| *atom);
                let place = place.unwrap_or_else(|place| {
                    self.above.insert(place, (*atom, 0));
                    place
                });
                (&mut self.above[place].1, *factor)
            }
            None => {
                changed.is_below = true;
                (&mut self.below, of_below)
            }
        };
        let step = match factor {
            1 => missing,
            _ => missing.div_ceil(factor.unsigned_abs()),
        };
        *value = value.checked_add(i128::try_from(step).ok()?)?;
        Some(())
    }
}

/// The values that are not the same anymore.
#[derive(Default)]
struct Changed {
    atoms: Vec<Atom>,
    /// Almost all of them.
    is_below: bool,
}

impl Changed {
    fn is_empty(&self) -> bool {
        self.atoms.is_empty() && !self.is_below
    }

    fn clear(&mut self) {
        self.atoms.clear();
        self.is_below = false;
    }

    fn has_one_of(&self, sum: &Sum) -> bool {
        let mut factors = sum.factors.iter();
        self.is_below || factors.any(|(atom, _)| self.atoms.contains(atom))
    }
}
