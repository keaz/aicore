//! Sums of whole numbers, `2 * a - b + 3`, and what follows from facts about them.
//!
//! Each fact says that a sum is at least 0. [`Facts::has_conflict`] combines facts
//! until one is about no name and wrong, such as `-1 >= 0`. The numbers here have no
//! limits, so a fact about an `Int` holds whatever its type is. A calculation that is
//! too large gives no answer, which means "not proved". The same is true when the
//! [`Effort`] is used up.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// A number that no program can change: the value of a name at one moment.
pub(super) type Atom = u32;

/// So many facts at a time are enough for the loops that people write.
const MAX_FACTS: usize = 300;
/// An atom that no value has.
const WHOLE: Atom = Atom::MAX;

/// The work for one function. It counts sums and expressions and no time, so a program
/// gets the same answers on each computer.
#[derive(Debug)]
pub(super) struct Effort {
    most: Cell<usize>,
    done: Cell<usize>,
    /// Whether a proof looks only at the facts that have to do with it. Then a way that is
    /// not possible proves less, and all other answers are the same.
    is_focused: bool,
}

/// The limit and the steps before a part of the work with its own limit.
pub(super) struct PartOfEffort {
    outer: (usize, usize),
}

impl Effort {
    pub(super) fn new(most: usize) -> Self {
        Self {
            most: Cell::new(most),
            done: Cell::new(0),
            is_focused: false,
        }
    }

    pub(super) fn focused(most: usize) -> Self {
        Self {
            is_focused: true,
            ..Self::new(most)
        }
    }

    /// Whether there was enough left for `work`.
    pub(super) fn spend(&self, work: usize) -> bool {
        self.done.set(self.done.get().saturating_add(work));
        !self.is_used_up()
    }

    /// From now on, the limit is `most` steps, or all that is left, until `end`.
    pub(super) fn part(&self, most: usize) -> PartOfEffort {
        let outer = (self.most.get(), self.done.get());
        self.most.set(most.min(outer.0.saturating_sub(outer.1)));
        self.done.set(0);
        PartOfEffort { outer }
    }

    /// Goes back to the limit before `part`. Gives the steps since then, and whether they
    /// were enough.
    pub(super) fn end(&self, part: PartOfEffort) -> (usize, bool) {
        let (done, was_enough) = (self.done.get(), !self.is_used_up());
        self.most.set(part.outer.0);
        self.done.set(part.outer.1.saturating_add(done));
        (done, was_enough)
    }

    /// Whether less than half is left.
    pub(super) fn is_low(&self) -> bool {
        self.done.get() > self.most.get() / 2
    }

    pub(super) fn is_used_up(&self) -> bool {
        self.done.get() > self.most.get()
    }

    /// Whether the work went on for so long after the limit that it has to stop now.
    pub(super) fn is_over(&self) -> bool {
        self.done.get() / 4 > self.most.get()
    }

    #[cfg(test)]
    pub(super) fn done(&self) -> usize {
        self.done.get()
    }
}

/// The sum of a number and of atoms, each with its factor.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub(super) struct Sum {
    /// In the order of the atoms, without a factor 0.
    factors: Vec<(Atom, i128)>,
    number: i128,
}

impl Sum {
    pub(super) fn number(number: i128) -> Self {
        Self {
            factors: Vec::new(),
            number,
        }
    }

    pub(super) fn atom(atom: Atom) -> Self {
        Self {
            factors: vec![(atom, 1)],
            number: 0,
        }
    }

    /// The number, when no atom is in the sum.
    pub(super) fn as_number(&self) -> Option<i128> {
        self.factors.is_empty().then_some(self.number)
    }

    pub(super) fn atoms(&self) -> impl Iterator<Item = Atom> + '_ {
        self.factors.iter().map(|(atom, _)| *atom)
    }

    fn factor_of(&self, atom: Atom) -> i128 {
        let index = self.factors.binary_search_by_key(&atom, |(atom, _)| *atom);
        index.map_or(0, |index| self.factors[index].1)
    }

    /// `self + factor * other`.
    pub(super) fn plus(&self, factor: i128, other: &Sum) -> Option<Sum> {
        let number = self.number.checked_add(factor.checked_mul(other.number)?)?;
        let mut factors = Vec::with_capacity(self.factors.len() + other.factors.len());
        let mut own = self.factors.iter().copied().peekable();
        for (atom, times) in &other.factors {
            while let Some(before) = own.next_if(|(known, _)| known < atom) {
                factors.push(before);
            }
            let known = own.next_if(|(known, _)| known == atom);
            let known = known.map_or(0, |(_, times)| times);
            let sum = known.checked_add(factor.checked_mul(*times)?)?;
            if sum != 0 {
                factors.push((*atom, sum));
            }
        }
        factors.extend(own);
        Some(Sum { factors, number })
    }

    pub(super) fn times(&self, factor: i128) -> Option<Sum> {
        Sum::default().plus(factor, self)
    }

    /// The largest number that divides all factors, and 0 without a factor.
    fn divisor(&self) -> Option<i128> {
        let factors = self.factors.iter();
        let divisor = factors.fold(0u128, |divisor, (_, factor)| {
            greatest_common_divisor(divisor, factor.unsigned_abs())
        });
        i128::try_from(divisor).ok()
    }

    /// The fact with the smallest factors that says the same about whole numbers.
    fn reduced(mut self) -> Sum {
        if let Some(divisor) = self.divisor().filter(|divisor| *divisor > 1) {
            self.factors.iter_mut().for_each(|(_, it)| *it /= divisor);
            self.number = self.number.div_euclid(divisor);
        }
        self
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

    /// Each of `sums` is at least 0. One that is too large says nothing.
    pub(super) fn add_all(&mut self, sums: impl IntoIterator<Item = Option<Sum>>) {
        sums.into_iter().flatten().for_each(|sum| self.add(sum));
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

    /// The facts that `self` and `other` have. Without enough work left, there are none.
    pub(super) fn common(&self, other: &Facts, effort: &Effort) -> Facts {
        if !effort.spend(self.at_least_zero.len() + self.not_zero.len()) {
            return Facts::default();
        }
        let at_least_zero = self.at_least_zero.intersection(&other.at_least_zero);
        let not_zero = self.not_zero.intersection(&other.not_zero);
        Facts {
            at_least_zero: at_least_zero.cloned().collect(),
            not_zero: not_zero.cloned().collect(),
        }
    }

    /// `atoms`, and all atoms that a chain of facts connects with them.
    pub(super) fn connected(&self, atoms: impl IntoIterator<Item = Atom>) -> BTreeSet<Atom> {
        let mut with_atom = BTreeMap::<Atom, Vec<&Sum>>::new();
        for fact in self.at_least_zero.iter().chain(&self.not_zero) {
            for atom in fact.atoms() {
                with_atom.entry(atom).or_default().push(fact);
            }
        }
        let mut connected = BTreeSet::new();
        let mut open = atoms.into_iter().collect::<Vec<_>>();
        while let Some(atom) = open.pop() {
            if connected.insert(atom) {
                let facts = with_atom.remove(&atom).unwrap_or_default();
                open.extend(facts.into_iter().flat_map(Sum::atoms));
            }
        }
        connected
    }

    /// Whether `sum >= 0` follows from the facts.
    pub(super) fn prove(&self, sum: &Sum, effort: &Effort) -> bool {
        // The opposite is `-sum - 1 >= 0`.
        let opposite = sum.times(-1).and_then(|sum| sum.plus(-1, &Sum::number(1)));
        opposite.is_some_and(|opposite| self.excludes([opposite], effort))
    }

    /// Whether `sum == 0` is not possible.
    pub(super) fn exclude_zero(&self, sum: &Sum, effort: &Effort) -> bool {
        let negated = sum.times(-1);
        negated.is_some_and(|negated| self.excludes([sum.clone(), negated], effort))
    }

    /// The smallest and the largest value that `sum` can have, if there are such limits.
    pub(super) fn limits_of(&self, sum: &Sum, effort: &Effort) -> (Option<i128>, Option<i128>) {
        let facts = self.at_least_zero.iter().cloned().collect::<Vec<_>>();
        match limits(&facts, Some(sum), effort) {
            Limits::Between(lowest, highest) => (lowest, highest),
            Limits::Impossible | Limits::Unknown => (None, None),
        }
    }

    /// Whether the facts are not possible together with `more`, sums that are at least 0.
    fn excludes<const N: usize>(&self, more: [Sum; N], effort: &Effort) -> bool {
        if effort.is_used_up() {
            return false;
        }
        if effort.is_focused && N > 0 {
            let more = more.map(Sum::reduced);
            let own = more.iter().flat_map(Sum::atoms).collect();
            let all = self.connected(more.iter().flat_map(Sum::atoms));
            // The facts about the same atoms are often enough, and they are few.
            return self.exclude_about(&own, &more, effort)
                || (all != own && self.exclude_about(&all, &more, effort));
        }
        let mut at_least_zero = self.at_least_zero.iter().cloned().collect::<Vec<_>>();
        at_least_zero.extend(more.map(Sum::reduced));
        is_impossible(at_least_zero, &self.not_zero, effort)
    }

    /// Whether the facts that have only the atoms `atoms` are not possible together with
    /// `more`.
    fn exclude_about(&self, atoms: &BTreeSet<Atom>, more: &[Sum], effort: &Effort) -> bool {
        let belongs = |fact: &&Sum| {
            let mut own = fact.atoms().peekable();
            own.peek().is_some() && own.all(|atom| atoms.contains(&atom))
        };
        let at_least_zero = self.at_least_zero.iter().filter(belongs).chain(more);
        let not_zero = self.not_zero.iter().filter(belongs).cloned().collect();
        is_impossible(at_least_zero.cloned().collect(), &not_zero, effort)
    }

    /// Whether no numbers fulfill the facts. `false` can also mean that the answer is
    /// not known.
    pub(super) fn has_conflict(&self, effort: &Effort) -> bool {
        self.excludes([], effort)
    }
}

/// Whether no numbers make all of `facts` at least 0 and none of `not_zero` 0.
fn is_impossible(mut facts: Vec<Sum>, not_zero: &BTreeSet<Sum>, effort: &Effort) -> bool {
    if !effort.spend(not_zero.len()) {
        return false;
    }
    // The sums without their number, and the values that they do not have.
    let mut excluded = BTreeMap::<Sum, BTreeSet<i128>>::new();
    for sum in not_zero {
        let is_negative = sum.factors.first().is_some_and(|(_, factor)| *factor < 0);
        let sum = if is_negative {
            sum.times(-1)
        } else {
            Some(sum.clone())
        };
        let Some((mut sum, divisor)) = sum.and_then(|sum| sum.divisor().map(|it| (sum, it))) else {
            continue;
        };
        if divisor == 0 {
            if sum.number == 0 {
                return true;
            }
            continue;
        }
        // `2 * a + 1` is never 0.
        if sum.number % divisor != 0 {
            continue;
        }
        let Some(value) = (sum.number / divisor).checked_neg() else {
            continue;
        };
        sum.number = 0;
        excluded.entry(sum.reduced()).or_default().insert(value);
    }
    if excluded.is_empty() {
        return matches!(limits(&facts, None, effort), Limits::Impossible);
    }
    // `a != 0` says something as soon as 0 is the smallest or the largest value of `a`.
    loop {
        let before = facts.len();
        for (sum, values) in &excluded {
            let (lowest, highest) = match limits(&facts, Some(sum), effort) {
                Limits::Impossible => return true,
                Limits::Unknown => return false,
                Limits::Between(lowest, highest) => (lowest, highest),
            };
            let next = |limit: Option<i128>, step: i128| {
                let mut value = limit?;
                while values.contains(&value) {
                    value = value.checked_add(step)?;
                }
                (Some(value) != limit).then_some(value)
            };
            let above = next(lowest, 1).and_then(|it| sum.plus(-1, &Sum::number(it)));
            let below = next(highest, -1).and_then(|it| Sum::number(it).plus(-1, sum));
            facts.extend(above.into_iter().chain(below));
        }
        if facts.len() == before {
            return false;
        }
    }
}

/// What facts say about the values of a sum.
enum Limits {
    /// No numbers fulfill the facts.
    Impossible,
    Unknown,
    /// The smallest and the largest value, if there are such limits.
    Between(Option<i128>, Option<i128>),
}

/// The limits of `sum`. Removes one atom after the other: a fact with `a` and one with
/// `-a` give one without it. What is left at the end are facts about numbers, and about
/// `sum`.
fn limits(facts: &[Sum], sum: Option<&Sum>, effort: &Effort) -> Limits {
    if !effort.spend(facts.len()) {
        return Limits::Unknown;
    }
    let mut open = OpenFacts::default();
    for fact in facts {
        open.add(fact.clone());
    }
    if let Some(sum) = sum {
        // `WHOLE - sum == 0`
        let is_sum = Sum::atom(WHOLE).plus(-1, sum);
        let negated = is_sum.as_ref().and_then(|it| it.times(-1));
        let (Some(is_sum), Some(negated)) = (is_sum, negated) else {
            return Limits::Unknown;
        };
        open.add(is_sum);
        open.add(negated);
    }
    loop {
        if open.is_impossible {
            return Limits::Impossible;
        }
        let uses = open.uses.iter().filter(|(atom, _)| **atom != WHOLE);
        let cheapest = uses.min_by_key(|(_, uses)| uses.above * uses.below);
        let Some(atom) = cheapest.map(|(atom, _)| *atom) else {
            break;
        };
        let (above, below) = open.take(atom);
        if !effort.spend(1 + above.len() * below.len()) {
            return Limits::Unknown;
        }
        for above in &above {
            for below in &below {
                let factor = below.factor_of(atom).checked_neg();
                let sum = factor.and_then(|factor| above.times(factor));
                let sum = sum.and_then(|sum| sum.plus(above.factor_of(atom), below));
                let Some(sum) = sum else {
                    return Limits::Unknown;
                };
                open.add(sum);
            }
        }
        if open.numbers.len() > MAX_FACTS {
            return Limits::Unknown;
        }
    }
    // Only facts about `WHOLE` are left, with the factors 1 and -1.
    let limit = |factor| open.numbers.get(&vec![(WHOLE, factor)]).copied();
    match (limit(1).and_then(i128::checked_neg), limit(-1)) {
        (Some(lowest), Some(highest)) if lowest > highest => Limits::Impossible,
        (lowest, highest) => Limits::Between(lowest, highest),
    }
}

/// Facts that lose one atom after the other.
#[derive(Default)]
struct OpenFacts {
    /// The factors of each fact, and its number. Only the lowest number counts among facts
    /// with the same factors.
    numbers: HashMap<Vec<(Atom, i128)>, i128>,
    uses: BTreeMap<Atom, Uses>,
    is_impossible: bool,
}

#[derive(Default)]
struct Uses {
    /// How many facts have the atom with a positive factor.
    above: usize,
    below: usize,
    /// The factors of the facts that had the atom when they came.
    facts: Vec<Vec<(Atom, i128)>>,
}

impl OpenFacts {
    fn add(&mut self, sum: Sum) {
        let sum = sum.reduced();
        if sum.factors.is_empty() {
            self.is_impossible |= sum.number < 0;
            return;
        }
        if let Some(number) = self.numbers.get_mut(&sum.factors) {
            *number = sum.number.min(*number);
            return;
        }
        for (atom, factor) in &sum.factors {
            let uses = self.uses.entry(*atom).or_default();
            match *factor > 0 {
                true => uses.above += 1,
                false => uses.below += 1,
            }
            uses.facts.push(sum.factors.clone());
        }
        self.numbers.insert(sum.factors, sum.number);
    }

    /// Removes the facts with `atom`. Gives those with a positive factor, and the others.
    fn take(&mut self, atom: Atom) -> (Vec<Sum>, Vec<Sum>) {
        let uses = self.uses.remove(&atom).unwrap_or_default();
        let mut taken = Vec::new();
        for factors in uses.facts {
            // Another atom may have taken the fact away.
            let Some(number) = self.numbers.remove(&factors) else {
                continue;
            };
            for (other, factor) in &factors {
                if let Some(uses) = self.uses.get_mut(other) {
                    match *factor > 0 {
                        true => uses.above -= 1,
                        false => uses.below -= 1,
                    }
                }
            }
            taken.push(Sum { factors, number });
        }
        taken.into_iter().partition(|sum| sum.factor_of(atom) > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::{Effort, Facts, Sum};

    /// `a * x0 + b * x1 + c`.
    fn sum(a: i128, b: i128, c: i128) -> Sum {
        let x = Sum::atom(0).times(a).expect("a");
        let with_y = x.plus(b, &Sum::atom(1)).expect("b");
        with_y.plus(1, &Sum::number(c)).expect("c")
    }

    fn effort() -> Effort {
        Effort::new(10_000)
    }

    #[test]
    fn combines_facts() {
        let mut facts = Facts::default();
        facts.add(sum(-1, 1, -1)); // x < y
        facts.add(sum(1, 0, 0)); // x >= 0
        assert!(facts.prove(&sum(0, 1, -1), &effort()), "y >= 1");
        assert!(!facts.prove(&sum(0, 1, -2), &effort()), "y >= 2");
        assert!(!facts.has_conflict(&effort()));
        facts.add(sum(0, -1, 0)); // y <= 0
        assert!(facts.has_conflict(&effort()));
    }

    #[test]
    fn knows_that_numbers_are_whole() {
        let mut facts = Facts::default();
        facts.add(sum(2, 0, -1)); // 2 * x >= 1
        assert!(facts.prove(&sum(1, 0, -1), &effort()), "x >= 1");
    }

    #[test]
    fn uses_an_inequality_when_one_side_is_known() {
        let mut facts = Facts::default();
        facts.add_not_zero(sum(1, 0, 0)); // x != 0
        assert!(!facts.prove(&sum(1, 0, -1), &effort()));
        facts.add(sum(1, 0, 0)); // x >= 0
        assert!(facts.prove(&sum(1, 0, -1), &effort()), "x >= 1");
        facts.add_zero(sum(1, 0, 0));
        assert!(facts.has_conflict(&effort()));
    }

    #[test]
    fn a_number_that_is_too_large_proves_nothing() {
        let mut facts = Facts::default();
        facts.add(sum(i128::MAX, 1, 0));
        facts.add(sum(-(i128::MAX - 1), 1, i128::MIN));
        assert!(!facts.prove(&sum(0, 1, 0), &effort()));
        assert_eq!(Sum::number(i128::MAX).plus(1, &Sum::number(1)), None);
    }

    #[test]
    fn many_excluded_values_need_little_work() {
        let mut facts = Facts::default();
        facts.add(sum(1, 0, 0));
        for value in 0..200 {
            facts.add_not_zero(sum(1, 0, -value));
        }
        assert!(facts.prove(&sum(1, 0, -200), &effort()));
        assert!(!facts.prove(&sum(1, 0, -201), &effort()));
    }

    #[test]
    fn nothing_is_proved_without_work() {
        let mut facts = Facts::default();
        facts.add(sum(1, 0, 0));
        let effort = Effort::new(20);
        assert!(facts.prove(&sum(1, 0, 0), &effort));
        while effort.spend(1) {}
        assert!(effort.is_low() && effort.is_used_up() && !effort.is_over());
        assert!(!facts.prove(&sum(1, 0, 0), &effort));
        assert!(!facts
            .common(&facts, &effort)
            .prove(&sum(1, 0, 0), &Effort::new(100)));
        effort.spend(100);
        assert!(effort.is_over());
    }

    #[test]
    fn a_part_of_the_work_has_its_own_limit() {
        let effort = Effort::new(100);
        effort.spend(10);
        let part = effort.part(20);
        assert!(effort.spend(20) && !effort.spend(1));
        assert_eq!(effort.end(part), (21, false));
        assert!(!effort.is_used_up());
        assert_eq!(effort.done(), 31);
        // A part never has more than what is left.
        let part = effort.part(1000);
        assert!(effort.spend(69) && !effort.spend(1));
        assert_eq!(effort.end(part), (70, false));
        assert!(effort.is_used_up());
    }

    /// The fact about `a` alone is enough, and the facts about `b` are only read when it is
    /// not.
    #[test]
    fn a_focused_proof_finds_near_and_connected_facts() {
        let mut facts = Facts::default();
        facts.add(sum(1, 0, 0));
        facts.add(sum(-1, 1, 0));
        facts.add(sum(0, -1, 5));
        let effort = Effort::focused(1000);
        assert!(facts.prove(&sum(1, 0, 0), &effort));
        assert!(facts.prove(&sum(-1, 0, 5), &effort));
        assert!(!facts.prove(&sum(-1, 0, 4), &effort));
    }

    #[test]
    fn keeps_what_two_ways_have_in_common() {
        let mut left = Facts::default();
        left.add(sum(1, 0, 0));
        left.add(sum(0, 1, 0));
        let mut right = Facts::default();
        right.add(sum(1, 0, 0));
        let both = left.common(&right, &effort());
        assert!(both.prove(&sum(1, 0, 0), &effort()));
        assert!(!both.prove(&sum(0, 1, 0), &effort()));
    }
}
