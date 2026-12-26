//! What a function costs together with the functions that it calls.
//!
//! The facts of a function are those of its own code and of everything that it can
//! run. For each fact, a search goes from the places that have it against the calls to
//! all functions that reach one. It visits each function once, so it ends for
//! functions that call each other, and it finds the same facts as repeating the union
//! over all calls until nothing changes. The first way that it finds is a shortest one,
//! and it is the witness.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use super::events::{Event, Origin, Trace};
use super::llvm::{Place, Source};
use super::model::{Costs, Operation, Unknown};

/// An operation that a function can do, or a reason why its costs are not known.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fact {
    Does(Operation),
    Unknown(Unknown),
}

/// The longest way that a witness shows.
pub const MOST_STEPS: usize = 32;

/// One place on the way from a function to an operation: a call, or at the end the
/// call that does the operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// The name of the function with the place in the generated code.
    pub symbol: String,
    pub source: Source,
    /// `None` for code that the compiler adds.
    pub place: Option<Place>,
    pub origin: Origin,
    /// What the place calls, by its name in the generated code.
    pub callee: String,
    pub in_loop: bool,
}

/// A way to one place that has the fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Witness {
    pub steps: Vec<Step>,
    /// How many steps are left out after the first `MOST_STEPS - 1`, before the last.
    pub left_out: usize,
}

/// What the analysis knows about one operation in a function and all that it calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// No code that the function can run does it.
    Absent,
    /// Some code does it, and the witness leads there. The rest can be unknown too: then
    /// [`Summaries::costs`] has the reasons.
    Possible(Witness),
    /// Nothing known does it, but some code is not known: the reasons, with the place
    /// for each that has one.
    Unknown(BTreeMap<Unknown, Option<Witness>>),
}

/// The part of a function that callers with known arguments run, or the function with
/// each function that its parameters can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Node {
    function: usize,
    is_whole: bool,
}

impl Node {
    fn index(self) -> usize {
        self.function * 2 + usize::from(self.is_whole)
    }
}

/// The first step on a shortest way: an event, and the function that it runs.
#[derive(Debug, Clone, Copy)]
struct Next {
    event: usize,
    node: Option<Node>,
}

/// The costs of each function that has code.
pub struct Summaries {
    trace: Trace,
    symbols: Vec<String>,
    functions: HashMap<String, usize>,
    /// For each fact, the first step by the index of the node.
    ways: BTreeMap<Fact, Vec<Option<Next>>>,
}

impl Summaries {
    pub fn new(trace: Trace) -> Self {
        let mut all: BTreeSet<&str> = trace.functions.keys().map(String::as_str).collect();
        all.extend(trace.events.iter().map(|event| event.symbol.as_str()));
        let symbols: Vec<String> = all.into_iter().map(str::to_string).collect();
        let functions: HashMap<String, usize> = symbols
            .iter()
            .enumerate()
            .map(|(at, symbol)| (symbol.clone(), at))
            .collect();
        let mut summaries = Self {
            trace,
            symbols,
            functions,
            ways: BTreeMap::new(),
        };
        summaries.find_ways();
        summaries
    }

    pub fn trace(&self) -> &Trace {
        &self.trace
    }

    fn find_ways(&mut self) {
        // The calls of each node, from the callee to the callers, in the order of the
        // events. The first caller that the search finds is the witness.
        let mut callers: Vec<Vec<(Node, usize)>> = vec![Vec::new(); self.symbols.len() * 2];
        let mut own: BTreeMap<Fact, Vec<(Node, usize)>> = BTreeMap::new();
        for (at, event) in self.trace.events.iter().enumerate() {
            let function = self.functions[&event.symbol];
            for is_whole in [false, true] {
                let node = Node { function, is_whole };
                for fact in facts(&event.costs) {
                    own.entry(fact).or_default().push((node, at));
                }
                let mut calls = |functions: &BTreeSet<String>, is_whole: bool| {
                    for callee in functions {
                        let callee = Node {
                            function: self.functions[callee],
                            is_whole,
                        };
                        callers[callee.index()].push((node, at));
                    }
                };
                calls(&event.calls, false);
                calls(&event.by_address, true);
                if is_whole {
                    for callback in &event.callbacks {
                        let part = &self.trace.by_target[&callback.target];
                        calls(&part.calls, false);
                        calls(&part.by_address, true);
                    }
                }
            }
            for callback in &event.callbacks {
                let node = Node {
                    function,
                    is_whole: true,
                };
                for fact in facts(&self.trace.by_target[&callback.target].costs) {
                    own.entry(fact).or_default().push((node, at));
                }
            }
        }
        for (fact, places) in own {
            let mut ways: Vec<Option<Next>> = vec![None; callers.len()];
            let mut open = VecDeque::new();
            for (node, event) in places {
                if ways[node.index()].is_none() {
                    ways[node.index()] = Some(Next { event, node: None });
                    open.push_back(node);
                }
            }
            while let Some(callee) = open.pop_front() {
                for (caller, event) in &callers[callee.index()] {
                    let way = &mut ways[caller.index()];
                    if way.is_none() {
                        *way = Some(Next {
                            event: *event,
                            node: Some(callee),
                        });
                        open.push_back(*caller);
                    }
                }
            }
            self.ways.insert(fact, ways);
        }
    }

    /// The functions of the generated code for a function of the source: one for each
    /// instance of a generic function, and none when nothing uses it. The file, the line
    /// and the name together stand for one function of the source.
    pub fn instances<'a>(
        &'a self,
        is_function: impl Fn(&Source) -> bool + 'a,
    ) -> impl Iterator<Item = &'a str> {
        let functions = self.trace.functions.iter();
        functions
            .filter(move |(_, source)| is_function(source))
            .map(|(symbol, _)| symbol.as_str())
    }

    /// Everything that a call of `symbol` can do, over all calls. `None` when there is
    /// no code for it.
    pub fn costs(&self, symbol: &str) -> Option<Costs> {
        let node = self.node(symbol)?;
        let mut costs = Costs::default();
        for (fact, ways) in &self.ways {
            if ways[node.index()].is_some() {
                match fact {
                    Fact::Does(operation) => costs.add(*operation, false),
                    Fact::Unknown(reason) => {
                        costs.unknown.insert(reason.clone());
                    }
                }
            }
        }
        Some(costs)
    }

    /// Whether a call of `symbol` can do `operation`.
    pub fn answer(&self, symbol: &str, operation: Operation) -> Answer {
        if self.node(symbol).is_none() {
            return Answer::Unknown(BTreeMap::from([(Unknown::NoInstance, None)]));
        }
        if let Some(witness) = self.witness(symbol, &Fact::Does(operation)) {
            return Answer::Possible(witness);
        }
        let reasons = self.ways.keys().filter_map(|fact| match fact {
            Fact::Unknown(reason) => Some((reason.clone(), Some(self.witness(symbol, fact)?))),
            Fact::Does(_) => None,
        });
        let reasons: BTreeMap<Unknown, Option<Witness>> = reasons.collect();
        match reasons.is_empty() {
            true => Answer::Absent,
            false => Answer::Unknown(reasons),
        }
    }

    fn node(&self, symbol: &str) -> Option<Node> {
        let function = *self.functions.get(symbol)?;
        Some(Node {
            function,
            is_whole: true,
        })
    }

    /// A shortest way from `symbol` to a place with `fact`.
    pub fn witness(&self, symbol: &str, fact: &Fact) -> Option<Witness> {
        let ways = self.ways.get(fact)?;
        let mut next = ways[self.node(symbol)?.index()]?;
        let mut steps = Vec::new();
        let mut left_out = 0;
        loop {
            if steps.len() == MOST_STEPS {
                steps.pop();
                left_out += 1;
            }
            steps.push(self.step(next));
            let Some(node) = next.node else {
                return Some(Witness { steps, left_out });
            };
            next = ways[node.index()].expect("the way goes on");
        }
    }

    fn step(&self, next: Next) -> Step {
        let event = &self.trace.events[next.event];
        Step {
            symbol: event.symbol.clone(),
            source: event.source.clone(),
            place: event.place,
            origin: event.origin,
            callee: match next.node {
                Some(node) => self.symbols[node.function].clone(),
                None => event.callee.clone(),
            },
            in_loop: event.in_loop,
        }
    }

    /// The events in the code of `symbol` itself.
    pub fn events<'a>(&'a self, symbol: &'a str) -> impl Iterator<Item = &'a Event> {
        self.trace
            .events
            .iter()
            .filter(move |event| event.symbol == symbol)
    }
}

fn facts(costs: &Costs) -> impl Iterator<Item = Fact> + '_ {
    let operations = costs.operations.keys().copied().map(Fact::Does);
    operations.chain(costs.unknown.iter().cloned().map(Fact::Unknown))
}
