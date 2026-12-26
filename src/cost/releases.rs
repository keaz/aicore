//! Whether a release can have to wait.
//!
//! The runtime runs releases inside each other: that of a `Vec[String]` runs those of
//! the texts. Beyond a limit the next one waits in a list, and the list needs memory. So
//! a release costs an `allocate` when too many of them can run inside each other. Here
//! the routines that a release can run are counted. Those of a type that contains
//! itself form a circle, and so do those of most closures and `dyn` values: they have
//! no known end.
//!
//! Each call counts as the outermost release. When it is not, the release around it runs
//! the same routines and more, so that one has the costs. User code is never inside of a
//! release: the runtime starts a new count for a `drop` method.

use std::collections::HashMap;

use super::calls::{Calls, Reached};
use super::model::{Operation, Unknown};

/// A function, and whether it runs through its address, so that nobody knows its
/// arguments.
type Key = (String, bool);

/// For each function that was looked at, the most releases that it runs inside each
/// other. One more than the limit stands for all larger numbers.
#[derive(Default)]
pub struct Depths {
    index: HashMap<Key, usize>,
    depths: Vec<usize>,
}

/// What a function or a call runs.
#[derive(Default)]
struct Runs {
    /// What is known without the functions below.
    depth: usize,
    /// The functions, each with the releases around it.
    functions: Vec<(Key, usize)>,
}

impl Calls<'_> {
    /// Adds the memory for the list when a release in `reached` can have to wait.
    pub(super) fn with_list(&self, mut reached: Reached) -> Reached {
        let nests = |name: &String| {
            let function = self.runtime().get(name);
            function.is_some_and(|function| function.nests_releases)
        };
        let has_release = reached.is_release || reached.in_runtime.iter().any(nests);
        if has_release && self.depth(&reached) > self.runtime().nested_releases {
            reached.costs.add(Operation::Allocate, false);
            reached.costs.add(Operation::Bookkeeping, false);
        }
        reached
    }

    /// The most releases inside each other that a call starts.
    fn depth(&self, reached: &Reached) -> usize {
        let runs = self.runs(reached);
        let functions = runs.functions.iter();
        let depths = functions.map(|(key, around)| self.depth_of(key) + around);
        depths.fold(runs.depth, usize::max)
    }

    fn runs(&self, reached: &Reached) -> Runs {
        let is_open =
            |reason: &Unknown| matches!(reason, Unknown::FunctionValue | Unknown::Contents);
        let around = usize::from(reached.is_release);
        let by_address = reached.by_address.iter().chain(&reached.in_runtime);
        let by_address = by_address.map(|name| ((name.clone(), true), around));
        let callee = reached.callee.iter().map(|name| ((name.clone(), false), 0));
        Runs {
            depth: match reached.costs.unknown.iter().any(is_open) {
                true => self.runtime().nested_releases + 1,
                false => around,
            },
            functions: by_address.chain(callee).collect(),
        }
    }

    fn depth_of(&self, key: &Key) -> usize {
        if !self.depths().borrow().index.contains_key(key) {
            self.find_depths(key.clone());
        }
        let known = self.depths().borrow();
        known.depths[known.index[key]]
    }

    /// Finds the depth of a function and of all that it runs.
    fn find_depths(&self, first: Key) {
        let mut known = self.depths().borrow_mut();
        let Depths { index, depths } = &mut *known;
        let mut found: Vec<(usize, Vec<(usize, usize)>)> = Vec::new();
        let mut open = vec![first.clone()];
        index.insert(first, depths.len());
        depths.push(0);
        while let Some(key) = open.pop() {
            let at = index[&key];
            let mut to = Vec::new();
            for runs in self.runs_of(&key) {
                depths[at] = depths[at].max(runs.depth);
                for (function, around) in runs.functions {
                    let next = *index.entry(function).or_insert_with_key(|function| {
                        open.push(function.clone());
                        depths.push(0);
                        depths.len() - 1
                    });
                    to.push((next, around));
                }
            }
            found.push((at, to));
        }
        // A circle with a release goes up to the limit, and one without stays as it is.
        let most = self.runtime().nested_releases + 1;
        let mut is_changed = true;
        while is_changed {
            is_changed = false;
            for (at, to) in &found {
                let inside = to.iter().map(|(next, around)| depths[*next] + around);
                let depth = inside.fold(depths[*at], usize::max).min(most);
                is_changed |= depth > depths[*at];
                depths[*at] = depth;
            }
        }
    }

    fn runs_of(&self, (name, by_address): &Key) -> Vec<Runs> {
        if let Some(function) = self.module().functions.get(name) {
            let calls = function.blocks.iter().flat_map(|block| &block.calls);
            let calls = calls.map(|call| self.runs(&self.reached_without_list(name, call)));
            // Whoever calls the function by its name knows what is in its parameters.
            let callbacks = self.callbacks(name).filter(|_| *by_address);
            let callbacks =
                callbacks.map(|callback| self.runs(&self.target_without_list(&callback.target)));
            calls.chain(callbacks).collect()
        } else if let Some(function) = self.runtime().get(name) {
            vec![self.runs(&self.kept_without_list(function))]
        } else {
            // C code of the program. It cannot call the functions of a whole program.
            Vec::new()
        }
    }
}
