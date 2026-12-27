//! Finds the same function in two reports. Its key stays when lines or folders change. A
//! function can also have another module or another name.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde::Serialize;

use super::read::{Function, Saved};
use crate::cost::contracts::is_judged;

/// How sure it is that two functions are the same one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    Key,
    /// It has the same name in another module.
    Moved,
    /// It has the same places in the same module, and no other function has them.
    Renamed,
    MaybeRenamed,
}

#[derive(Debug, Clone, Copy)]
pub struct Pair<'r> {
    pub before: &'r Function,
    pub after: &'r Function,
    pub by: Match,
    /// Nothing but the place in the program says that this is the same function.
    pub is_guess: bool,
}

#[derive(Debug, Default)]
pub struct Pairs<'r> {
    pub pairs: Vec<Pair<'r>>,
    pub added: Vec<&'r Function>,
    pub removed: Vec<&'r Function>,
}

type Entry<'r> = (&'r str, &'r Function);

impl<'r> Pairs<'r> {
    pub fn new(before_report: &'r Saved, after_report: &'r Saved) -> Self {
        let is_closure = |(_, function): &Entry| closure_of(&function.key).is_some();
        let (closures_before, mut before): (Vec<_>, Vec<_>) =
            before_report.functions().partition(is_closure);
        let (closures_after, mut after): (Vec<_>, Vec<_>) =
            after_report.functions().partition(is_closure);
        let mut found = Self::default();
        found.skip_unused(&mut before, &after);
        found.pair(&mut before, &mut after, Match::Key, |(input, it)| {
            Some((*input, it.key.as_str()))
        });
        found.pair(&mut before, &mut after, Match::Key, |(_, it)| Some(&it.key));
        found.pair_without_code(&mut before, &mut after);
        // An instance with other types is not another name of the function.
        let is_instance = |functions: &'r Saved| {
            let names = functions.functions();
            let names: BTreeSet<_> = names.map(|(_, it)| without_types(&it.key)).collect();
            move |(_, it): &Entry| names.contains(without_types(&it.key))
        };
        let (gone, mut before): (Vec<_>, Vec<_>) =
            before.into_iter().partition(is_instance(after_report));
        let (new, mut after): (Vec<_>, Vec<_>) =
            after.into_iter().partition(is_instance(before_report));
        found.pair(&mut before, &mut after, Match::Moved, |(_, it)| {
            Some((name_in_module(&it.key), names_of_parameters(it)))
        });
        found.pair(&mut before, &mut after, Match::Renamed, |(_, it)| {
            Some((module_of(&it.key), shape(it)?))
        });
        found.pair_equal_shapes(&mut before, &mut after);
        let count = found.pairs.len();
        found.pair(&mut before, &mut after, Match::MaybeRenamed, |(_, it)| {
            let around = without_types(&it.key).rsplit_once("::").map(|it| it.0);
            Some((around, names_of_parameters(it)))
        });
        for pair in &mut found.pairs[count..] {
            pair.is_guess = true;
        }
        found.pair_closures(closures_before, closures_after);
        let removed = before.into_iter().chain(gone);
        found.removed.extend(removed.map(|it| it.1));
        found
            .added
            .extend(after.into_iter().chain(new).map(|it| it.1));
        found
    }

    /// Whether the reports have a function in common. Each program has a `main`: that one
    /// counts only in the same module, or in the same file when it has no module.
    pub fn is_same_program(&self) -> bool {
        self.pairs.iter().filter(|pair| !pair.is_guess).any(|pair| {
            let (before, after) = (pair.before, pair.after);
            let key = &after.key;
            let key = key.split_once("::closure#").map_or(&**key, |(it, _)| it);
            let is_there = before.key == after.key
                && (!module_of(key).is_empty() || before.file == after.file);
            is_there || name_in_module(key) != "main"
        })
    }

    fn add(&mut self, before: &'r Function, after: &'r Function, by: Match) {
        self.pairs.push(Pair {
            before,
            after,
            by,
            is_guess: false,
        });
    }

    /// Pairs the functions for which `name` gives the same answer, when only one in each
    /// report has it.
    fn pair<K: Ord>(
        &mut self,
        before: &mut Vec<Entry<'r>>,
        after: &mut Vec<Entry<'r>>,
        by: Match,
        name: impl Fn(&Entry<'r>) -> Option<K>,
    ) {
        let old = only_ones(before, &name);
        let new = only_ones(after, &name);
        let mut paired = [HashSet::new(), HashSet::new()];
        for (name, at) in old {
            if let Some(found) = new.get(&name) {
                self.add(before[at].1, after[*found].1, by);
                paired[0].insert(at);
                paired[1].insert(*found);
            }
        }
        for (list, paired) in [before, after].into_iter().zip(paired) {
            let mut at = 0..;
            list.retain(|_| !at.next().is_some_and(|at| paired.contains(&at)));
        }
    }

    /// A function that nothing used before had no answers. So its first use is no change
    /// of the function: the instance is new.
    fn skip_unused(&mut self, before: &mut Vec<Entry<'r>>, after: &[Entry<'r>]) {
        before.retain(|(_, old)| {
            let is_used =
                |(_, new): &Entry| !is_without_code(new) && without_types(&new.key) == old.key;
            !is_without_code(old) || !after.iter().any(is_used)
        });
    }

    /// The last use of a generic function is gone: it has no code, and its key no types.
    fn pair_without_code(&mut self, before: &mut Vec<Entry<'r>>, after: &mut Vec<Entry<'r>>) {
        after.retain(|(_, function)| {
            let is_instance = |(_, it): &Entry| {
                is_without_code(function) && without_types(&it.key) == function.key
            };
            let known = before.iter().position(is_instance);
            let known = known.map(|at| before.remove(at).1);
            if let Some(known) = known {
                self.add(known, function, Match::Key);
            }
            known.is_none()
        });
    }

    /// Several functions have the same places. Each pair of them gives the same answer.
    fn pair_equal_shapes(&mut self, before: &mut Vec<Entry<'r>>, after: &mut Vec<Entry<'r>>) {
        after.retain(|(_, function)| {
            let Some(wanted) = shape(function) else {
                return true;
            };
            let known = before
                .iter()
                .position(|(_, it)| shape(it).as_ref() == Some(&wanted));
            let known = known.map(|at| before.remove(at).1);
            if let Some(known) = known {
                self.add(known, function, Match::MaybeRenamed);
            }
            known.is_none()
        });
    }

    /// A closure is the one with the same number in the same function. The numbers change
    /// when a function has more closures than before, or fewer. Then those with the same
    /// places come first.
    fn pair_closures(&mut self, before: Vec<Entry<'r>>, after: Vec<Entry<'r>>) {
        let mut around: BTreeMap<&str, (&str, Match)> = BTreeMap::new();
        for pair in self.pairs.iter().filter(|pair| !pair.is_guess) {
            let names = (
                without_types(&pair.after.key),
                without_types(&pair.before.key),
            );
            around.insert(names.0, (names.1, pair.by));
        }
        // By the function around them as it was called before, and the types.
        let mut groups: BTreeMap<(&str, &str), Closures> = BTreeMap::new();
        for (_, closure) in before {
            let group = groups.entry(function_and_types(&closure.key)).or_default();
            group.before.push(closure);
        }
        for (_, closure) in after {
            let (of, types) = function_and_types(&closure.key);
            let (of, by) = *around.get(of).unwrap_or(&(of, Match::Key));
            let group = groups.entry((of, types)).or_default();
            group.after.push((closure, by));
        }
        for Closures { mut before, after } in groups.into_values() {
            if before.len() == after.len() {
                for (old, (new, by)) in before.into_iter().zip(after) {
                    self.add(old, new, by);
                }
                continue;
            }
            let mut after = after;
            for is_equal in [true, false] {
                after.retain(|(closure, by)| {
                    let known = before
                        .iter()
                        .position(|it| !is_equal || shape(it) == shape(closure));
                    let known = known.map(|at| before.remove(at));
                    if let Some(known) = known {
                        self.add(known, closure, *by);
                    }
                    known.is_none()
                });
            }
            self.removed.extend(before);
            self.added.extend(after.into_iter().map(|it| it.0));
        }
    }
}

/// The closures of one function, or of one instance of it.
#[derive(Default)]
struct Closures<'r> {
    before: Vec<&'r Function>,
    after: Vec<(&'r Function, Match)>,
}

/// `list::first` and `[Int]` for `list::first::closure#1[Int]`.
fn function_and_types(closure: &str) -> (&str, &str) {
    let types = &closure[without_types(closure).len()..];
    (closure_of(closure).unwrap_or_default(), types)
}

/// The names that only one entry has, with its index.
fn only_ones<'r, K: Ord>(
    entries: &[Entry<'r>],
    name: impl Fn(&Entry<'r>) -> Option<K>,
) -> BTreeMap<K, usize> {
    let mut found: BTreeMap<K, Option<usize>> = BTreeMap::new();
    for (at, entry) in entries.iter().enumerate() {
        if let Some(name) = name(entry) {
            let known = found.entry(name);
            known.and_modify(|it| *it = None).or_insert(Some(at));
        }
    }
    let found = found.into_iter();
    found.filter_map(|(name, at)| Some((name, at?))).collect()
}

/// `list::first` for `list::first[Int]`, and `Shape[Circle]::area` as it is.
pub fn without_types(key: &str) -> &str {
    if !key.ends_with(']') {
        return key;
    }
    let mut open = 0;
    for (at, letter) in key.char_indices().rev() {
        match letter {
            ']' => open += 1,
            '[' => open -= 1,
            _ => {}
        }
        if open == 0 {
            return &key[..at];
        }
    }
    key
}

/// The function around a closure: `list::sum` for `list::sum::closure#1`.
pub fn closure_of(key: &str) -> Option<&str> {
    key.rsplit_once("::closure#").map(|(around, _)| around)
}

pub fn is_without_code(function: &Function) -> bool {
    function.unknown.iter().eq(["no_instance"])
}

/// `shop.orders` for `shop.orders::Order::total`. A file without a module has none.
fn module_of(key: &str) -> &str {
    let first = key.split_once("::").map_or("", |(first, _)| first);
    match first.starts_with(char::is_uppercase) {
        true => "",
        false => first,
    }
}

fn name_in_module(key: &str) -> &str {
    let module = module_of(key);
    key[module.len()..].trim_start_matches("::")
}

fn names_of_parameters(function: &Function) -> Vec<&str> {
    let names = function.parameters.iter();
    names.map(|parameter| parameter.name.as_str()).collect()
}

/// What stays in a function that only has another name.
type Shape<'r> = (Vec<String>, BTreeSet<&'r str>, Vec<String>, Vec<String>);

/// `None` in the short form, and for a function without costs: many have that shape.
fn shape(function: &Function) -> Option<Shape<'_>> {
    let details = function.details.as_ref()?;
    let judged = |names: &mut dyn Iterator<Item = &String>| {
        let names: Vec<_> = names.filter(|it| is_judged(it)).cloned().collect();
        names.join(" ")
    };
    let mut places: Vec<String> = Vec::new();
    for site in &details.sites {
        let own = judged(&mut site.operations.keys());
        let reached = judged(&mut site.reaches.iter().flatten());
        if !own.is_empty() || !reached.is_empty() {
            let kind = site.key.split([':', '#']).next().unwrap_or_default();
            places.push(format!("{kind} {own}, {reached}, {}", site.in_loop));
        }
    }
    if places.is_empty() {
        return None;
    }
    places.sort();
    let shares = details.shares.iter();
    let mut shares: Vec<String> = shares
        .map(|it| format!("{} {} {} {}", it.ty, it.reason, it.kept_by.kind, it.in_loop))
        .collect();
    shares.sort();
    let parameters = function.parameters.iter();
    let parameters = parameters.map(|it| format!("{:?} {:?}", it.mode, it.value));
    let answers = function.possible.iter().filter(|it| is_judged(it));
    let answers = answers.chain(&function.unknown).map(String::as_str);
    Some((parameters.collect(), answers.collect(), places, shares))
}
