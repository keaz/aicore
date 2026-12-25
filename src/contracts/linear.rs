//! Sums of whole numbers, `2 * a - b + 3`, and what follows from facts about them.
//!
//! Each fact says that a sum is at least 0. [`Facts::has_conflict`] combines facts
//! until one is about no name and wrong, such as `-1 >= 0`. The numbers here have no
//! limits, so a fact about an `Int` holds whatever its type is. A calculation that is
//! too large gives no answer, which means "not proved".

use std::collections::{BTreeMap, BTreeSet};

/// A number that no program can change: the value of a name at one moment.
pub(super) type Atom = u32;

/// So many facts at a time are enough for the loops that people write.
const MAX_FACTS: usize = 300;

/// The sum of a number and of atoms, each with its factor.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(super) struct Sum {
    factors: BTreeMap<Atom, i128>,
    number: i128,
}

impl Sum {
    pub(super) fn number(number: i128) -> Self {
        Self {
            factors: BTreeMap::new(),
            number,
        }
    }

    pub(super) fn atom(atom: Atom) -> Self {
        Self {
            factors: BTreeMap::from([(atom, 1)]),
            number: 0,
        }
    }

    /// The number, when no atom is in the sum.
    pub(super) fn as_number(&self) -> Option<i128> {
        self.factors.is_empty().then_some(self.number)
    }

    pub(super) fn atoms(&self) -> impl Iterator<Item = Atom> + '_ {
        self.factors.keys().copied()
    }

    /// `self + factor * other`.
    pub(super) fn plus(&self, factor: i128, other: &Sum) -> Option<Sum> {
        let mut sum = self.clone();
        sum.number = sum.number.checked_add(factor.checked_mul(other.number)?)?;
        for (atom, times) in &other.factors {
            let known = sum.factors.entry(*atom).or_insert(0);
            *known = known.checked_add(factor.checked_mul(*times)?)?;
            if *known == 0 {
                sum.factors.remove(atom);
            }
        }
        Some(sum)
    }

    pub(super) fn times(&self, factor: i128) -> Option<Sum> {
        Sum::default().plus(factor, self)
    }

    /// The fact with the smallest factors that says the same about whole numbers.
    fn reduced(mut self) -> Sum {
        let divisor = self.factors.values().fold(0u128, |divisor, factor| {
            greatest_common_divisor(divisor, factor.unsigned_abs())
        });
        match i128::try_from(divisor) {
            Ok(divisor) if divisor > 1 => {
                self.factors.values_mut().for_each(|it| *it /= divisor);
                self.number = self.number.div_euclid(divisor);
                self
            }
            _ => self,
        }
    }
}

fn greatest_common_divisor(a: u128, b: u128) -> u128 {
    match b {
        0 => a,
        _ => greatest_common_divisor(b, a % b),
    }
}

/// Sums that are at least 0, and sums that are not 0.
#[derive(Debug, Clone, Default)]
pub(super) struct Facts {
    at_least_zero: BTreeSet<Sum>,
    not_zero: BTreeSet<Sum>,
}

impl Facts {
    /// `sum >= 0`.
    pub(super) fn add(&mut self, sum: Sum) {
        self.at_least_zero.insert(sum.reduced());
    }

    /// `sum == 0`.
    pub(super) fn add_zero(&mut self, sum: Sum) {
        if let Some(negated) = sum.times(-1) {
            self.add(negated);
        }
        self.add(sum);
    }

    /// `sum != 0`.
    pub(super) fn add_not_zero(&mut self, sum: Sum) {
        self.not_zero.insert(sum);
    }

    /// The facts that `self` and `other` have.
    pub(super) fn common(&self, other: &Facts) -> Facts {
        let at_least_zero = self.at_least_zero.intersection(&other.at_least_zero);
        let not_zero = self.not_zero.intersection(&other.not_zero);
        Facts {
            at_least_zero: at_least_zero.cloned().collect(),
            not_zero: not_zero.cloned().collect(),
        }
    }

    /// `atoms`, and all atoms that a chain of facts connects with them.
    pub(super) fn connected(&self, atoms: impl IntoIterator<Item = Atom>) -> BTreeSet<Atom> {
        let mut connected = atoms.into_iter().collect::<BTreeSet<_>>();
        loop {
            let before = connected.len();
            for fact in self.at_least_zero.iter().chain(&self.not_zero) {
                if fact.atoms().any(|atom| connected.contains(&atom)) {
                    connected.extend(fact.atoms());
                }
            }
            if connected.len() == before {
                return connected;
            }
        }
    }

    /// Whether `sum >= 0` follows from the facts.
    pub(super) fn prove(&self, sum: &Sum) -> bool {
        // The opposite is `-sum - 1 >= 0`.
        let opposite = sum.times(-1).and_then(|sum| sum.plus(-1, &Sum::number(1)));
        opposite.is_some_and(|opposite| {
            let mut facts = self.clone();
            facts.at_least_zero.insert(opposite.reduced());
            facts.has_conflict()
        })
    }

    /// Whether no numbers fulfill the facts. `false` can also mean that the answer is
    /// not known.
    pub(super) fn has_conflict(&self) -> bool {
        let mut facts = self.at_least_zero.clone();
        let mut not_zero = self.not_zero.iter().collect::<Vec<_>>();
        // `a != 0` says something as soon as one of the sides is known.
        loop {
            if is_impossible(&facts) {
                return true;
            }
            let before = not_zero.len();
            not_zero.retain(|sum| {
                let one = Sum::number(1);
                let (Some(above), Some(below)) = (
                    sum.plus(-1, &one),
                    sum.times(-1).and_then(|sum| sum.plus(-1, &one)),
                ) else {
                    return false;
                };
                let excludes = |side: &Sum| {
                    let mut facts = facts.clone();
                    facts.insert(side.clone().reduced());
                    is_impossible(&facts)
                };
                match (excludes(&above), excludes(&below)) {
                    (false, false) => return true,
                    (true, _) => facts.insert(below.reduced()),
                    (false, true) => facts.insert(above.reduced()),
                };
                false
            });
            if not_zero.len() == before {
                return false;
            }
        }
    }
}

/// Removes one atom after the other: a fact with `a` and one with `-a` give one
/// without it. What is left at the end are facts about numbers.
fn is_impossible(facts: &BTreeSet<Sum>) -> bool {
    // Only the lowest number counts among facts with the same factors.
    let mut known = BTreeMap::new();
    let add = |known: &mut BTreeMap<BTreeMap<Atom, i128>, i128>, sum: Sum| {
        let sum = sum.reduced();
        let number = known.entry(sum.factors).or_insert(sum.number);
        *number = sum.number.min(*number);
    };
    facts.iter().for_each(|sum| add(&mut known, sum.clone()));
    loop {
        if known.get(&BTreeMap::new()).is_some_and(|it| *it < 0) {
            return true;
        }
        let mut uses = BTreeMap::<Atom, (usize, usize)>::new();
        for factors in known.keys() {
            for (atom, factor) in factors {
                let (above, below) = uses.entry(*atom).or_default();
                match *factor > 0 {
                    true => *above += 1,
                    false => *below += 1,
                }
            }
        }
        let cheapest = uses
            .into_iter()
            .min_by_key(|(_, (above, below))| above * below);
        let Some((atom, _)) = cheapest else {
            return false;
        };
        let (with, without): (Vec<_>, Vec<_>) = known
            .into_iter()
            .map(|(factors, number)| Sum { factors, number })
            .partition(|sum| sum.factors.contains_key(&atom));
        known = BTreeMap::new();
        without.into_iter().for_each(|sum| add(&mut known, sum));
        let (above, below): (Vec<_>, Vec<_>) =
            with.into_iter().partition(|sum| sum.factors[&atom] > 0);
        for above in &above {
            for below in &below {
                let factor = below.factors[&atom].checked_neg();
                let sum = factor.and_then(|factor| above.times(factor));
                let sum = sum.and_then(|sum| sum.plus(above.factors[&atom], below));
                let Some(sum) = sum else {
                    return false;
                };
                add(&mut known, sum);
            }
        }
        if known.len() > MAX_FACTS {
            return false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Facts, Sum};

    /// `a * x0 + b * x1 + c`.
    fn sum(a: i128, b: i128, c: i128) -> Sum {
        let x = Sum::atom(0).times(a).expect("a");
        let with_y = x.plus(b, &Sum::atom(1)).expect("b");
        with_y.plus(1, &Sum::number(c)).expect("c")
    }

    #[test]
    fn combines_facts() {
        let mut facts = Facts::default();
        facts.add(sum(-1, 1, -1)); // x < y
        facts.add(sum(1, 0, 0)); // x >= 0
        assert!(facts.prove(&sum(0, 1, -1)), "y >= 1");
        assert!(!facts.prove(&sum(0, 1, -2)), "y >= 2");
        assert!(!facts.has_conflict());
        facts.add(sum(0, -1, 0)); // y <= 0
        assert!(facts.has_conflict());
    }

    #[test]
    fn knows_that_numbers_are_whole() {
        let mut facts = Facts::default();
        facts.add(sum(2, 0, -1)); // 2 * x >= 1
        assert!(facts.prove(&sum(1, 0, -1)), "x >= 1");
    }

    #[test]
    fn uses_an_inequality_when_one_side_is_known() {
        let mut facts = Facts::default();
        facts.add_not_zero(sum(1, 0, 0)); // x != 0
        assert!(!facts.prove(&sum(1, 0, -1)));
        facts.add(sum(1, 0, 0)); // x >= 0
        assert!(facts.prove(&sum(1, 0, -1)), "x >= 1");
        facts.add_zero(sum(1, 0, 0));
        assert!(facts.has_conflict());
    }

    #[test]
    fn a_number_that_is_too_large_proves_nothing() {
        let mut facts = Facts::default();
        facts.add(sum(i128::MAX, 1, 0));
        facts.add(sum(-(i128::MAX - 1), 1, i128::MIN));
        assert!(!facts.prove(&sum(0, 1, 0)));
        assert_eq!(Sum::number(i128::MAX).plus(1, &Sum::number(1)), None);
    }

    #[test]
    fn keeps_what_two_ways_have_in_common() {
        let mut left = Facts::default();
        left.add(sum(1, 0, 0));
        left.add(sum(0, 1, 0));
        let mut right = Facts::default();
        right.add(sum(1, 0, 0));
        let both = left.common(&right);
        assert!(both.prove(&sum(1, 0, 0)));
        assert!(!both.prove(&sum(0, 1, 0)));
    }
}
