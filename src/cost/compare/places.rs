//! The places of a function in both versions. The work of a place counts, and not what
//! the source has there: a line can move, and a variable can get another name.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::read::{Function, Position, Share, Site, Step, Way};
use crate::cost::contracts::is_judged;
use crate::ownership::ShareFacts;

/// So often the code of a function that only one version has counts for its caller. Then
/// a call of such a function is a place like each other call. New functions that call each
/// other can have far too many ways.
const MOST_CALLS: usize = 500;

/// A place in a function, or in one that only this version has and that the function
/// calls.
#[derive(Debug, Clone)]
pub struct Place<'r> {
    pub function: &'r Function,
    pub site: &'r Site,
    pub in_loop: bool,
    /// The operations of the place itself: `always` or `sometimes`.
    pub own: BTreeMap<&'r str, &'r str>,
    /// Everything that can happen here, also in the called functions.
    pub all: BTreeSet<&'r str>,
    /// The keys of the version after the change.
    pub calls: BTreeSet<&'r str>,
}

/// A value with a second owner in such a function.
#[derive(Debug, Clone)]
pub struct Shared<'r> {
    pub function: &'r Function,
    pub share: &'r Share,
    pub in_loop: bool,
}

impl<'r> Shared<'r> {
    pub fn facts(&self) -> ShareFacts<'r> {
        let share = self.share;
        let name = share.kept_by.name.as_deref();
        // The module of a called function can have another name now.
        let is_call = share.kept_by.kind == "call";
        let last = |name: &'r str| name.rsplit('.').next().unwrap_or(name);
        ShareFacts {
            value: &share.value,
            ty: &share.ty,
            keeper: &share.kept_by.kind,
            keeper_name: if is_call { name.map(last) } else { name },
            reason: &share.reason,
            in_loop: self.in_loop,
        }
    }
}

/// What a function does, with the functions that only its version has.
#[derive(Debug, Default)]
pub struct Code<'r> {
    pub places: Vec<Place<'r>>,
    pub shares: Vec<Shared<'r>>,
    /// The functions around the one that `add_code` reads.
    around: Vec<&'r str>,
    calls: usize,
}

/// The functions of one version.
#[derive(Debug, Default)]
pub struct Version<'r> {
    /// Those that the other version does not have. Their code can come from a function
    /// that both have, or go there.
    pub only_here: HashMap<&'r str, &'r Function>,
    /// The key of the other functions in the version after the change.
    pub keys: HashMap<&'r str, &'r str>,
}

impl<'r> Version<'r> {
    pub fn code_of(&self, function: &'r Function) -> Code<'r> {
        let mut code = Code::default();
        self.add_code(function, false, &mut code);
        code
    }

    fn add_code(&self, function: &'r Function, in_loop: bool, code: &mut Code<'r>) {
        let Some(details) = &function.details else {
            return;
        };
        code.around.push(&function.key);
        code.shares
            .extend(details.shares.iter().map(|share| Shared {
                function,
                share,
                in_loop: in_loop || share.in_loop,
            }));
        for site in &details.sites {
            let in_loop = in_loop || site.in_loop;
            let mut calls = BTreeSet::new();
            let mut others = Vec::new();
            for key in site.calls.iter().map(String::as_str) {
                match self.only_here.get(key) {
                    Some(_) if code.around.contains(&key) => {}
                    Some(other) if code.calls < MOST_CALLS => {
                        code.calls += 1;
                        others.push(*other);
                    }
                    _ => {
                        calls.insert(*self.keys.get(key).unwrap_or(&key));
                    }
                }
            }
            if !calls.is_empty() || !site.operations.is_empty() {
                let place = Place::new(function, site, in_loop, calls);
                code.places.push(place);
            }
            for other in others {
                self.add_code(other, in_loop, code);
            }
        }
        code.around.pop();
    }
}

impl<'r> Place<'r> {
    fn new(
        function: &'r Function,
        site: &'r Site,
        in_loop: bool,
        calls: BTreeSet<&'r str>,
    ) -> Self {
        let operations = site.operations.iter();
        let own: BTreeMap<&str, &str> = operations
            .filter(|(name, _)| is_judged(name))
            .map(|(name, when)| (name.as_str(), when.as_str()))
            .collect();
        let reached = site.reaches.iter().flatten().map(String::as_str);
        let reached = reached.filter(|it| !calls.is_empty() && is_judged(it));
        Self {
            function,
            site,
            in_loop,
            all: reached.chain(own.keys().copied()).collect(),
            own,
            calls,
        }
    }

    /// The key without the number, which counts the equal places before this one.
    fn name(&self) -> &'r str {
        let key = &self.site.key;
        key.rsplit_once('#').map_or(key, |(name, _)| name)
    }

    pub fn way(&self) -> Way {
        let at = self.site.span.map(|point| Position {
            file: self.function.file.clone(),
            point,
        });
        Way {
            steps: vec![Step {
                function: self.function.key.clone(),
                site: Some(self.site.key.clone()),
                at,
                in_loop: self.site.in_loop,
            }],
            left_out: 0,
        }
    }

    fn is_same(&self, after: &Self) -> bool {
        self.name() == after.name() && self.calls == after.calls && self.has_equal_work(after)
    }

    fn has_equal_work(&self, after: &Self) -> bool {
        self.own == after.own && self.has_same_work(after)
    }

    /// The same work, but it can be more often than before.
    fn has_same_work(&self, after: &Self) -> bool {
        self.in_loop == after.in_loop && self.all == after.all
    }

    /// The place has the same text, or it calls the same function with another name.
    fn has_same_name(&self, after: &Self) -> bool {
        let is_same_call = !self.calls.is_empty() && self.calls == after.calls;
        self.name() == after.name() || is_same_call
    }
}

/// The places of one version only, and pairs that can have other work.
#[derive(Debug, Default)]
pub struct Differences<'r> {
    pub changed: Vec<(Place<'r>, Place<'r>)>,
    pub gone: Vec<Place<'r>>,
    pub new: Vec<Place<'r>>,
}

pub fn differences<'r>(mut before: Vec<Place<'r>>, mut after: Vec<Place<'r>>) -> Differences<'r> {
    let mut changed = Vec::new();
    let rules = [
        Place::is_same,
        Place::has_equal_work,
        Place::has_same_work,
        Place::has_same_name,
    ];
    for (step, is_equal) in rules.into_iter().enumerate() {
        after.retain(|new| {
            let known = before.iter().position(|old| is_equal(old, new));
            let known = known.map(|at| before.remove(at));
            let is_paired = known.is_some();
            if step >= 2 {
                changed.extend(known.map(|old| (old, new.clone())));
            }
            !is_paired
        });
    }
    let has_costs = |place: &Place| !place.all.is_empty();
    before.retain(has_costs);
    after.retain(has_costs);
    Differences {
        changed,
        gone: before,
        new: after,
    }
}
