//! Sums of whole numbers, `2 * a - b + 3`, and what follows from facts about them.
//!
//! Each fact says that a sum is at least 0. [`Facts::has_conflict`] combines facts
//! until one is about no name and wrong, such as `-1 >= 0`. The numbers here have no
//! limits, so a fact about an `Int` holds whatever its type is. A calculation that is
//! too large gives no answer, which means "not proved". The same is true when the
//! [`Effort`] is used up.

mod witness;

use std::cell::{Cell, OnceCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{BuildHasher, BuildHasherDefault, Hash, Hasher};
use std::ops::Deref;
use std::rc::Rc;

use witness::Witness;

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

    pub(super) fn done(&self) -> usize {
        self.done.get()
    }
}

/// The atoms of a sum with their factors, in the order of the atoms and without a factor 0.
/// Most sums have no atom or one. A walk copies its facts often, so the others share theirs.
#[derive(Debug, Clone, Default)]
enum Factors {
    #[default]
    None,
    One([(Atom, i128); 1]),
    Many(Rc<[(Atom, i128)]>),
}

impl Factors {
    fn new(factors: &[(Atom, i128)]) -> Self {
        match factors {
            [] => Factors::None,
            [factor] => Factors::One([*factor]),
            _ => Factors::Many(Rc::from(factors)),
        }
    }
}

impl Deref for Factors {
    type Target = [(Atom, i128)];

    #[inline]
    fn deref(&self) -> &Self::Target {
        match self {
            Factors::None => &[],
            Factors::One(factor) => factor,
            Factors::Many(factors) => factors,
        }
    }
}

impl PartialEq for Factors {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for Factors {}

impl PartialOrd for Factors {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Factors {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (**self).cmp(&**other)
    }
}

impl Hash for Factors {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for (atom, factor) in self.iter() {
            state.write_u32(*atom);
            state.write_i128(*factor);
        }
    }
}

/// A fast hash for sums. It decides only how fast a fact is found.
#[derive(Default)]
pub(super) struct QuickHasher(u64);

impl Hasher for QuickHasher {
    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }

    fn write(&mut self, bytes: &[u8]) {
        bytes
            .iter()
            .for_each(|byte| self.write_u64(u64::from(*byte)));
    }

    fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }

    fn write_i128(&mut self, value: i128) {
        self.write_u64(value as u64);
        self.write_u64((value >> 64) as u64);
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

pub(super) type QuickHash = BuildHasherDefault<QuickHasher>;

/// The sum of a number and of atoms, each with its factor.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub(super) struct Sum {
    factors: Factors,
    number: i128,
}

impl Sum {
    pub(super) fn number(number: i128) -> Self {
        Self {
            factors: Factors::None,
            number,
        }
    }

    pub(super) fn atom(atom: Atom) -> Self {
        Self {
            factors: Factors::One([(atom, 1)]),
            number: 0,
        }
    }

    /// The number, when no atom is in the sum.
    pub(super) fn as_number(&self) -> Option<i128> {
        self.factors.is_empty().then_some(self.number)
    }

    /// The atom, when the sum is only this one.
    pub(super) fn as_atom(&self) -> Option<Atom> {
        match self.factors[..] {
            [(atom, 1)] if self.number == 0 => Some(atom),
            _ => None,
        }
    }

    pub(super) fn atoms(&self) -> impl Iterator<Item = Atom> + '_ {
        self.factors.iter().map(|(atom, _)| *atom)
    }

    #[inline]
    fn factor_of(&self, atom: Atom) -> i128 {
        let index = self.factors.binary_search_by_key(&atom, |(atom, _)| *atom);
        index.map_or(0, |index| self.factors[index].1)
    }

    /// `self + factor * other`.
    pub(super) fn plus(&self, factor: i128, other: &Sum) -> Option<Sum> {
        let number = self.number.checked_add(factor.checked_mul(other.number)?)?;
        if other.factors.is_empty() {
            let factors = self.factors.clone();
            return Some(Sum { factors, number });
        }
        // Few sums have more atoms than the array has places.
        let mut few = [(0, 0); 12];
        let mut many = Vec::new();
        let most = self.factors.len() + other.factors.len();
        let factors = match few.get_mut(..most) {
            Some(few) => few,
            None => {
                many.resize(most, (0, 0));
                &mut many[..]
            }
        };
        let mut count = 0;
        let mut push = |factor: (Atom, i128)| {
            factors[count] = factor;
            count += 1;
        };
        let mut own = self.factors.iter().copied().peekable();
        for (atom, times) in other.factors.iter() {
            while let Some(before) = own.next_if(|(known, _)| known < atom) {
                push(before);
            }
            let known = own.next_if(|(known, _)| known == atom);
            let known = known.map_or(0, |(_, times)| times);
            let sum = known.checked_add(factor.checked_mul(*times)?)?;
            if sum != 0 {
                push((*atom, sum));
            }
        }
        own.for_each(&mut push);
        let factors = Factors::new(&factors[..count]);
        Some(Sum { factors, number })
    }

    pub(super) fn times(&self, factor: i128) -> Option<Sum> {
        Sum::default().plus(factor, self)
    }

    /// The largest number that divides all factors, and 0 without a factor.
    fn divisor(&self) -> Option<i128> {
        let factors = self.factors.iter();
        let divisor = factors.fold(0u128, |divisor, (_, factor)| match divisor {
            1 => 1,
            _ => greatest_common_divisor(divisor, factor.unsigned_abs()),
        });
        i128::try_from(divisor).ok()
    }

    /// The fact with the smallest factors that says the same about whole numbers.
    fn reduced(mut self) -> Sum {
        if let Some(divisor) = self.divisor().filter(|divisor| *divisor > 1) {
            let factors = self.factors.iter().map(|(atom, it)| (*atom, it / divisor));
            self.factors = match factors.len() {
                1 => factors.fold(Factors::None, |_, factor| Factors::One([factor])),
                _ => Factors::Many(factors.collect()),
            };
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

/// A set of atoms, with a bit for each.
#[derive(Debug, Default)]
pub(super) struct Atoms {
    bits: Vec<u64>,
    count: usize,
}

impl Atoms {
    fn insert(&mut self, atom: Atom) {
        let (index, bit) = (atom as usize / 64, 1 << (atom % 64));
        if self.bits.len() <= index {
            self.bits.resize(index + 1, 0);
        }
        self.count += usize::from(self.bits[index] & bit == 0);
        self.bits[index] |= bit;
    }

    #[inline]
    pub(super) fn contains(&self, atom: Atom) -> bool {
        let bits = self.bits.get(atom as usize / 64);
        bits.is_some_and(|bits| bits & (1 << (atom % 64)) != 0)
    }

    /// The atoms from the lowest to the highest.
    pub(super) fn iter(&self) -> impl Iterator<Item = Atom> + '_ {
        let end = self.bits.len() as Atom * 64;
        (0..end).filter(|atom| self.contains(*atom))
    }
}

/// Sums that are at least 0, and sums that are not 0.
///
/// The facts never change after they are there, so two ways share those from before they
/// parted.
#[derive(Debug, Clone, Default)]
pub(super) struct Facts {
    last: Option<Rc<Entry>>,
    /// The numbers of conditions that are true too and that no sum here says, see
    /// [`note`](Facts::note).
    noted: Option<Rc<[usize]>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Fact {
    sum: Sum,
    /// `sum != 0`, and not `sum >= 0`.
    is_not_zero: bool,
}

impl Fact {
    pub(super) fn atoms(&self) -> impl Iterator<Item = Atom> + '_ {
        self.sum.atoms()
    }
}

/// A fact and all facts before it.
#[derive(Debug)]
struct Entry {
    fact: Fact,
    hash: u64,
    /// A bit for each hash here and before. A fact without its bit is not there.
    seen: u64,
    count: usize,
    before: Option<Rc<Entry>>,
    /// Whether the facts here and before are not possible together, after a proof looked.
    has_conflict: Cell<Option<bool>>,
    /// Values that make the facts here and before true, after a proof looked for some.
    witness: OnceCell<Option<Rc<Witness>>>,
}

impl Entry {
    /// The sum, and whether it is not 0 instead of at least 0.
    #[inline]
    fn parts(&self) -> (&Sum, bool) {
        (&self.fact.sum, self.fact.is_not_zero)
    }
}

impl Drop for Entry {
    /// Without a call for each fact before, which would need much stack.
    fn drop(&mut self) {
        let mut before = self.before.take();
        while let Some(mut entry) = before.and_then(Rc::into_inner) {
            before = entry.before.take();
        }
    }
}

fn seen_bit(hash: u64) -> u64 {
    1 << (hash & 63)
}

#[cfg(test)]
thread_local! {
    /// Entries read by a walk on this thread. The proof budget counts sums, not list visits.
    pub(super) static FACT_VISITS: Cell<u64> = const { Cell::new(0) };
}

impl Facts {
    fn entries(&self) -> impl Iterator<Item = &Entry> + Clone {
        let entries = std::iter::successors(self.last.as_deref(), |entry| entry.before.as_deref());
        #[cfg(test)]
        let entries = entries.inspect(|_| FACT_VISITS.set(FACT_VISITS.get() + 1));
        entries
    }

    /// The sums that are at least 0.
    fn at_least_zero(&self) -> impl Iterator<Item = &Sum> + Clone {
        let facts = self.entries().filter(|it| !it.fact.is_not_zero);
        facts.map(|it| &it.fact.sum)
    }

    fn not_zero(&self) -> impl Iterator<Item = &Sum> + Clone {
        let facts = self.entries().filter(|it| it.fact.is_not_zero);
        facts.map(|it| &it.fact.sum)
    }

    fn count(&self) -> usize {
        self.last.as_ref().map_or(0, |last| last.count)
    }

    fn insert(&mut self, sum: Sum, is_not_zero: bool) {
        if let Some((fact, hash)) = self.new_fact(sum, is_not_zero) {
            self.push(fact, hash);
        }
    }

    fn new_fact(&self, sum: Sum, is_not_zero: bool) -> Option<(Fact, u64)> {
        let hash = QuickHash::default().hash_one(&sum);
        let bit = seen_bit(hash);
        let seen = self.last.as_ref().map_or(0, |last| last.seen);
        let fact = Fact { sum, is_not_zero };
        let is_known = |entry: &Entry| entry.hash == hash && entry.fact == fact;
        (seen & bit == 0 || !self.entries().any(is_known)).then_some((fact, hash))
    }

    fn push(&mut self, fact: Fact, hash: u64) {
        let seen = self.last.as_ref().map_or(0, |last| last.seen);
        self.last = Some(Rc::new(Entry {
            fact,
            hash,
            seen: seen | seen_bit(hash),
            count: self.count() + 1,
            before: self.last.take(),
            has_conflict: Cell::new(None),
            witness: OnceCell::new(),
        }));
    }

    /// Add `atom + low >= 0` and `high - atom >= 0` for the given constants.
    /// Each atom occurs once, and its two bounds have opposite factors. A bound can
    /// therefore occur only in the original facts. Looking through the new bounds too
    /// would make a sum with many independent atoms take quadratic work.
    pub(super) fn with_atom_bounds(
        &self,
        atoms: &Atoms,
        constants: impl Fn(Atom) -> [Option<i128>; 2],
    ) -> Self {
        let mut facts = self.clone();
        for atom in atoms.iter() {
            for (bound, factor) in constants(atom).into_iter().zip([1, -1]) {
                if let Some(number) = bound {
                    let sum = Sum {
                        factors: Factors::One([(atom, factor)]),
                        number,
                    };
                    if let Some((fact, hash)) = self.new_fact(sum, false) {
                        facts.push(fact, hash);
                    }
                }
            }
        }
        facts
    }

    /// `sum >= 0`.
    pub(super) fn add(&mut self, sum: Sum) {
        self.insert(sum.reduced(), false);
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
        self.insert(sum, true);
    }

    /// The condition with this number is true. Only the caller knows what it says, and no proof
    /// here uses it.
    pub(super) fn note(&mut self, condition: usize) {
        let noted = self.noted().iter().copied();
        self.noted = Some(noted.chain([condition]).collect());
    }

    /// The numbers from [`note`](Facts::note).
    pub(super) fn noted(&self) -> &[usize] {
        self.noted.as_deref().unwrap_or_default()
    }

    fn noted_in_both(&self, other: &Facts) -> Option<Rc<[usize]>> {
        let (own, others) = (self.noted.as_ref()?, other.noted.as_ref()?);
        if Rc::ptr_eq(own, others) {
            return Some(own.clone());
        }
        let both = own.iter().filter(|it| others.contains(it));
        Some(both.copied().collect())
    }

    /// The facts that both have because they come from the same way.
    fn shared(&self, other: &Facts) -> Facts {
        let (mut own, mut other) = (self.last.as_ref(), other.last.as_ref());
        while let (Some(a), Some(b)) = (own, other) {
            if Rc::ptr_eq(a, b) {
                return Facts {
                    last: own.cloned(),
                    noted: None,
                };
            }
            if a.count >= b.count {
                own = a.before.as_ref();
            }
            if b.count >= a.count {
                other = b.before.as_ref();
            }
        }
        Facts::default()
    }

    /// The facts since `before`, from which `self` comes.
    pub(super) fn since(&self, before: &Facts) -> Vec<Fact> {
        let shared = self.shared(before).count();
        let new = self.entries().take(self.count() - shared);
        new.map(|it| it.fact.clone()).collect()
    }

    /// Adds a fact of other facts.
    pub(super) fn add_fact(&mut self, fact: &Fact) {
        self.insert(fact.sum.clone(), fact.is_not_zero);
    }

    /// The facts that `self` and `other` have. Without enough work left, there are none.
    pub(super) fn common(&self, other: &Facts, effort: &Effort) -> Facts {
        let shared = self.shared(other);
        let own_count = self.count() - shared.count();
        let work = match effort.is_focused {
            true => 1 + own_count,
            false => self.count(),
        };
        if !effort.spend(work) {
            return Facts::default();
        }
        let others = other.entries().take(other.count() - shared.count());
        let others = others.collect::<Vec<_>>();
        let own = self.entries().take(own_count).collect::<Vec<_>>();
        let mut common = shared;
        common.noted = self.noted_in_both(other);
        for entry in own.into_iter().rev() {
            let has_it = |it: &&Entry| it.hash == entry.hash && it.fact == entry.fact;
            if others.iter().any(|it| has_it(it)) {
                let Fact { sum, is_not_zero } = &entry.fact;
                common.insert(sum.clone(), *is_not_zero);
                continue;
            }
            if effort.is_focused && !entry.fact.is_not_zero {
                let weaker = weaker(&entry.fact.sum, &others);
                let sum = weaker.or_else(|| {
                    let sum = &entry.fact.sum;
                    other.prove(sum, effort).then(|| sum.clone())
                });
                sum.into_iter().for_each(|sum| common.insert(sum, false));
            }
        }
        if effort.is_focused {
            // What `other` says and `self` proves.
            for entry in others.iter().rev().filter(|it| !it.fact.is_not_zero) {
                let sum = &entry.fact.sum;
                if !common.has(sum) && self.prove(sum, effort) {
                    common.insert(sum.clone(), false);
                }
            }
        }
        common
    }

    /// `atoms`, and all atoms that a chain of facts connects with them.
    pub(super) fn connected(&self, atoms: impl IntoIterator<Item = Atom>) -> Atoms {
        let mut connected = Atoms::default();
        atoms.into_iter().for_each(|atom| connected.insert(atom));
        // A fact about one atom connects nothing.
        let facts = self.entries().map(|entry| &entry.fact.sum);
        let mut open = facts.filter(|it| it.factors.len() > 1).collect::<Vec<_>>();
        loop {
            let before = connected.count;
            open.retain(|fact| {
                let is_near = fact.atoms().any(|atom| connected.contains(atom));
                if is_near {
                    fact.atoms().for_each(|atom| connected.insert(atom));
                }
                !is_near
            });
            if connected.count == before {
                return connected;
            }
        }
    }

    /// Values that make all facts true, if they are easy to find.
    fn witness(&self) -> Option<Rc<Witness>> {
        let Some(last) = &self.last else {
            return Some(Rc::default());
        };
        let found = last.witness.get_or_init(|| {
            let mut entries = self.entries();
            let known = entries.find_map(|it| Some((it.count, it.witness.get()?)));
            let (count, before) = match known {
                Some((count, before)) => (count, before.clone()?),
                None => (0, Rc::default()),
            };
            let facts = self.entries().map(Entry::parts);
            let new = facts.clone().take(last.count - count);
            if new.clone().all(|fact| before.fulfills(fact)) {
                return Some(before);
            }
            let mut witness = Rc::unwrap_or_clone(before);
            let is_found = witness.fulfill(new, facts.skip(last.count - count));
            is_found.then(|| Rc::new(witness))
        });
        found.clone()
    }

    /// The number that `sum` has when all facts are true, if this is easy to find. There can
    /// be others.
    pub(super) fn example_of(&self, sum: &Sum) -> Option<i128> {
        self.witness()?.number_of(sum)
    }

    /// Whether one of the facts alone says that `sum >= 0`.
    fn has(&self, sum: &Sum) -> bool {
        match sum.factors.is_empty() {
            true => sum.number >= 0,
            false => self
                .at_least_zero()
                .any(|fact| fact.number <= sum.number && fact.factors == sum.factors),
        }
    }

    /// Whether `sum >= 0` follows from the facts.
    pub(super) fn prove(&self, sum: &Sum, effort: &Effort) -> bool {
        if effort.is_focused && self.has(sum) {
            return effort.spend(1);
        }
        let witness = effort.is_focused.then(|| self.witness()).flatten();
        let number = witness.as_ref().and_then(|it| it.number_of(sum));
        if number.is_some_and(|number| number < 0) {
            effort.spend(1);
            return false;
        }
        // The opposite is `-sum - 1 >= 0`.
        let Some(opposite) = Sum::number(-1).plus(-1, sum) else {
            return false;
        };
        if let Some(witness) = witness {
            effort.spend(1 + self.count() / 16);
            let new = std::iter::once((&opposite, false));
            let facts = self.entries().map(Entry::parts);
            if Rc::unwrap_or_clone(witness).fulfill(new, facts) {
                return false;
            }
        }
        self.excludes([opposite], effort)
    }

    /// Whether `sum == 0` is not possible.
    pub(super) fn exclude_zero(&self, sum: &Sum, effort: &Effort) -> bool {
        let negated = sum.times(-1);
        negated.is_some_and(|negated| self.excludes([sum.clone(), negated], effort))
    }

    /// The smallest and the largest value that `sum` can have, if there are such limits.
    pub(super) fn limits_of(&self, sum: &Sum, effort: &Effort) -> (Option<i128>, Option<i128>) {
        let near = effort.is_focused.then(|| self.connected(sum.atoms()));
        let is_near = |fact: &&Sum| {
            let near = near.as_ref();
            near.is_none_or(|near| fact.atoms().any(|atom| near.contains(atom)))
        };
        let facts = self.at_least_zero().filter(is_near).cloned();
        let facts = facts.collect::<Vec<_>>();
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
            let mut own = Atoms::default();
            let atoms = more.iter().flat_map(Sum::atoms);
            atoms.for_each(|atom| own.insert(atom));
            let all = self.connected(more.iter().flat_map(Sum::atoms));
            // The facts about the same atoms are often enough, and they are few.
            return self.exclude_about(&own, &more, effort)
                || (all.count != own.count && self.exclude_about(&all, &more, effort));
        }
        let mut at_least_zero = self.at_least_zero().cloned().collect::<Vec<_>>();
        at_least_zero.extend(more.map(Sum::reduced));
        is_impossible(at_least_zero, &self.not_zero().collect::<Vec<_>>(), effort)
    }

    /// Whether the facts that have only the atoms `atoms` are not possible together with
    /// `more`.
    fn exclude_about(&self, atoms: &Atoms, more: &[Sum], effort: &Effort) -> bool {
        let belongs = |fact: &&Sum| {
            let mut own = fact.atoms().peekable();
            own.peek().is_some() && own.all(|atom| atoms.contains(atom))
        };
        let at_least_zero = self.at_least_zero().filter(belongs).chain(more);
        let not_zero = self.not_zero().filter(belongs).collect::<Vec<_>>();
        is_impossible(at_least_zero.cloned().collect(), &not_zero, effort)
    }

    /// Whether no numbers fulfill the facts. `false` can also mean that the answer is
    /// not known.
    pub(super) fn has_conflict(&self, effort: &Effort) -> bool {
        if !effort.is_focused {
            return self.excludes([], effort);
        }
        let Some(last) = &self.last else {
            return false;
        };
        if let Some(known) = last.has_conflict.get() {
            return known;
        }
        if effort.is_used_up() {
            return false;
        }
        if self.witness().is_some() {
            effort.spend(1);
            last.has_conflict.set(Some(false));
            return false;
        }
        let new = self
            .entries()
            .take_while(|it| it.has_conflict.get().is_none());
        let is_known = |it: &Entry| it.has_conflict.get() == Some(true);
        // Without a conflict before, only what has to do with the new facts can have one.
        let has_conflict = self
            .entries()
            .find(|it| it.has_conflict.get().is_some())
            .is_some_and(is_known)
            || self.is_impossible_about(new, effort);
        if !effort.is_used_up() {
            last.has_conflict.set(Some(has_conflict));
        }
        has_conflict
    }

    /// Whether `new`, and all facts that a chain connects with them, are not possible.
    fn is_impossible_about<'f>(
        &self,
        new: impl Iterator<Item = &'f Entry> + Clone,
        effort: &Effort,
    ) -> bool {
        let is_wrong = |it: &Entry| {
            it.fact.sum.factors.is_empty()
                && match it.fact.is_not_zero {
                    true => it.fact.sum.number == 0,
                    false => it.fact.sum.number < 0,
                }
        };
        if new.clone().any(is_wrong) {
            return true;
        }
        let atoms = self.connected(new.flat_map(|it| it.fact.sum.atoms()));
        self.exclude_about(&atoms, &[], effort)
    }
}

/// What `sum` and one of `others` have in common: `a >= 3` and `a >= 5` have `a >= 3`.
fn weaker(sum: &Sum, others: &[&Entry]) -> Option<Sum> {
    let others = others.iter().filter(|it| !it.fact.is_not_zero);
    let others = others.filter(|it| it.fact.sum.factors == sum.factors);
    let number = others.map(|it| it.fact.sum.number).min()?;
    let mut weaker = sum.clone();
    weaker.number = weaker.number.max(number);
    Some(weaker)
}

/// Whether no numbers make all of `facts` at least 0 and none of `not_zero` 0.
fn is_impossible(mut facts: Vec<Sum>, not_zero: &[&Sum], effort: &Effort) -> bool {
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
            Some((*sum).clone())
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
        let uses = open.uses.iter().filter(|(atom, _)| *atom != WHOLE);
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
        if open.count > MAX_FACTS {
            return Limits::Unknown;
        }
    }
    // Only facts about `WHOLE` are left, with the factors 1 and -1.
    let limit = |factor| open.number(&Factors::One([(WHOLE, factor)]));
    match (limit(1).and_then(i128::checked_neg), limit(-1)) {
        (Some(lowest), Some(highest)) if lowest > highest => Limits::Impossible,
        (lowest, highest) => Limits::Between(lowest, highest),
    }
}

/// Facts that lose one atom after the other.
#[derive(Default)]
struct OpenFacts {
    /// `None` for a fact that is not there anymore.
    facts: Vec<Option<Sum>>,
    /// The places of the facts, by their factors. Only the lowest number counts among facts
    /// with the same factors.
    places: HashMap<Factors, usize, QuickHash>,
    /// How many facts are there.
    count: usize,
    /// In the order of the atoms.
    uses: Vec<(Atom, Uses)>,
    is_impossible: bool,
}

#[derive(Default)]
struct Uses {
    /// How many facts have the atom with a positive factor.
    above: usize,
    below: usize,
    /// The places of the facts that had the atom when they came.
    facts: Vec<usize>,
}

impl OpenFacts {
    fn number(&self, factors: &Factors) -> Option<i128> {
        let fact = self.facts[*self.places.get(factors)?].as_ref();
        fact.map(|fact| fact.number)
    }

    fn add(&mut self, sum: Sum) {
        let sum = sum.reduced();
        if sum.factors.is_empty() {
            self.is_impossible |= sum.number < 0;
            return;
        }
        let place = self.facts.len();
        let known = *self.places.entry(sum.factors.clone()).or_insert(place);
        if let Some(Some(known)) = self.facts.get_mut(known) {
            known.number = sum.number.min(known.number);
            return;
        }
        self.places.insert(sum.factors.clone(), place);
        for (atom, factor) in sum.factors.iter() {
            let index = match self.uses.binary_search_by_key(atom, |(atom, _)| *atom) {
                Ok(index) => index,
                Err(index) => {
                    self.uses.insert(index, (*atom, Uses::default()));
                    index
                }
            };
            let uses = &mut self.uses[index].1;
            match *factor > 0 {
                true => uses.above += 1,
                false => uses.below += 1,
            }
            uses.facts.push(place);
        }
        self.facts.push(Some(sum));
        self.count += 1;
    }

    /// Removes the facts with `atom`. Gives those with a positive factor, and the others.
    fn take(&mut self, atom: Atom) -> (Vec<Sum>, Vec<Sum>) {
        let uses = match self.uses.binary_search_by_key(&atom, |(atom, _)| *atom) {
            Ok(index) => self.uses.remove(index).1,
            Err(_) => Uses::default(),
        };
        let mut above = Vec::with_capacity(uses.above);
        let mut below = Vec::with_capacity(uses.below);
        for place in uses.facts {
            // Another atom may have taken the fact away.
            let Some(fact) = self.facts[place].take() else {
                continue;
            };
            self.count -= 1;
            for (other, factor) in fact.factors.iter() {
                let index = self.uses.binary_search_by_key(other, |(atom, _)| *atom);
                if let Some((_, uses)) = index.ok().and_then(|index| self.uses.get_mut(index)) {
                    match *factor > 0 {
                        true => uses.above -= 1,
                        false => uses.below -= 1,
                    }
                }
            }
            match fact.factor_of(atom) > 0 {
                true => above.push(fact),
                false => below.push(fact),
            }
        }
        (above, below)
    }
}

#[cfg(test)]
mod tests {
    use super::{Effort, Facts, Sum, FACT_VISITS};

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
    fn atom_bounds_keep_the_order_and_only_skip_exact_duplicates() {
        let mut original = Facts::default();
        original.add(Sum::atom(0));
        original.add_not_zero(Sum::atom(1));
        let atoms = original.connected([4, 3, 2, 1, 0, 1]);
        let constants = |atom| match atom {
            2 => [None, None],
            3 => [Some(0), None],
            4 => [None, Some(i128::MAX)],
            _ => [Some(0), Some(255)],
        };
        let mut expected = original.clone();
        for atom in atoms.iter() {
            let value = Sum::atom(atom);
            let [low, high] = constants(atom);
            expected.add_all([
                low.and_then(|n| value.plus(1, &Sum::number(n))),
                high.and_then(|n| Sum::number(n).plus(-1, &value)),
            ]);
        }
        let typed = original.with_atom_bounds(&atoms, constants);
        assert_eq!(typed.since(&original), expected.since(&original));
        assert_eq!(typed.count(), 7);
        assert_eq!(original.count(), 2);
    }

    #[test]
    fn adding_bounds_does_not_rescan_the_bounds_just_added() {
        let mut original = Facts::default();
        original.add(Sum::atom(0));
        // Include an existing lower bound and enough distinct bounds to fill the
        // 64-bit hash filter. Each lookup needs at most the one original fact.
        let atoms = original.connected(0..256);
        FACT_VISITS.set(0);
        let typed = original.with_atom_bounds(&atoms, |_| [Some(0), Some(255)]);
        let visits = FACT_VISITS.get();
        assert_eq!(typed.count(), 2 * atoms.count);
        assert!(visits <= 2 * atoms.count as u64, "{visits} visits");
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

    /// Numbers that make the facts true and the sum negative say at once that there is no
    /// proof. Many small facts about two numbers give the same answer without them.
    #[test]
    fn an_example_changes_no_answer() {
        let mut different = Vec::new();
        for code in 0..3_i128.pow(6) {
            let digit = |place: u32| code / 3_i128.pow(place) % 3 - 1;
            let mut facts = Facts::default();
            facts.add(sum(digit(0), digit(1), digit(2)));
            facts.add(sum(digit(3), digit(4), digit(5)));
            facts.add(sum(-2, 1, 3));
            facts.add_not_zero(sum(1, 0, -1));
            let all = |effort: &Effort| {
                if facts.has_conflict(effort) {
                    return None;
                }
                let wanted = [sum(1, 0, 0), sum(0, 1, -1), sum(-1, 1, 2), sum(1, 1, 0)];
                Some(wanted.map(|wanted| facts.prove(&wanted, effort)))
            };
            let (focused, plain) = (all(&Effort::focused(10_000)), all(&effort()));
            if focused != plain {
                different.push((code, focused, plain));
            }
        }
        assert!(different.is_empty(), "{different:?}");
    }

    /// A long list of facts, and a sum about which they say nothing.
    #[test]
    fn a_proof_that_fails_needs_little_work() {
        let mut facts = Facts::default();
        for atom in 0..200 {
            let next = Sum::atom(atom + 1).plus(-1, &Sum::atom(atom));
            facts.add(next.expect("a small sum"));
        }
        let effort = Effort::focused(10_000);
        let wanted = Sum::atom(0).plus(-1, &Sum::atom(200));
        assert!(!facts.prove(&wanted.expect("a small sum"), &effort));
        assert!(effort.done() < 50, "{}", effort.done());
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
