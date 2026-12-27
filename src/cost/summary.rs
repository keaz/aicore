//! What a function costs together with the functions that it calls.
//!
//! The facts of a function are those of its own code and of everything that it can
//! run. For each fact, a search goes from the places that have it against the calls to
//! all functions that reach one. It visits each function once, so it ends for
//! functions that call each other, and it finds the same facts as repeating the union
//! over all calls until nothing changes. The first way that it finds is a shortest one,
//! and it is the witness.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use crate::codegen::{ClosureCode, Instance};
use crate::ir::SymbolId;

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
#[derive(Debug)]
pub struct Summaries {
    trace: Trace,
    symbols: Vec<String>,
    functions: HashMap<String, usize>,
    /// The indexes of the events in the code of each function.
    own_events: Vec<Vec<usize>>,
    /// For each fact, the first step by the index of the node.
    ways: BTreeMap<Fact, Vec<Option<Next>>>,
    /// The function of the program for each symbol that has one.
    instances: BTreeMap<String, Instance>,
    /// The closure of the program for each symbol that has one.
    closures: BTreeMap<String, ClosureCode>,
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
        let mut own_events = vec![Vec::new(); symbols.len()];
        for (at, event) in trace.events.iter().enumerate() {
            own_events[functions[&event.symbol]].push(at);
        }
        let mut summaries = Self {
            trace,
            symbols,
            functions,
            own_events,
            ways: BTreeMap::new(),
            instances: BTreeMap::new(),
            closures: BTreeMap::new(),
        };
        summaries.find_ways();
        summaries
    }

    /// Adds the function of the program for each symbol, see [`Summaries::code_of`].
    pub fn with_instances(self, instances: BTreeMap<String, Instance>) -> Self {
        Self { instances, ..self }
    }

    /// Adds the closure of the program for each symbol, see [`Summaries::closures`].
    pub fn with_closures(self, closures: BTreeMap<String, ClosureCode>) -> Self {
        Self { closures, ..self }
    }

    /// The closures of the program, by the symbols of their code.
    pub fn closures(&self) -> &BTreeMap<String, ClosureCode> {
        &self.closures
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
                for fact in self.facts_at(event, is_whole) {
                    own.entry(fact).or_default().push((node, at));
                }
                for callee in self.callees_at(event, is_whole) {
                    callers[callee.index()].push((node, at));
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

    /// The operations that a call of `symbol` can do.
    pub fn operations(&self, symbol: &str) -> impl Iterator<Item = Operation> + '_ {
        let node = self.node(symbol);
        Operation::ALL.into_iter().filter(move |operation| {
            let ways = self.ways.get(&Fact::Does(*operation));
            node.zip(ways)
                .is_some_and(|(node, ways)| ways[node.index()].is_some())
        })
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

    /// What the place of `event` does itself. The functions in the parameters count for
    /// the function as a whole.
    fn facts_at(&self, event: &Event, is_whole: bool) -> Vec<Fact> {
        let mut found: Vec<Fact> = facts(&event.costs).collect();
        for callback in event.callbacks.iter().filter(|_| is_whole) {
            found.extend(facts(&self.trace.by_target[&callback.target].costs));
        }
        found
    }

    /// The functions of the source that can run at the place of `event`.
    fn callees_at(&self, event: &Event, is_whole: bool) -> Vec<Node> {
        let mut found = Vec::new();
        let mut add = |functions: &BTreeSet<String>, is_whole: bool| {
            found.extend(functions.iter().map(|callee| Node {
                function: self.functions[callee],
                is_whole,
            }));
        };
        add(&event.calls, false);
        add(&event.by_address, true);
        for callback in event.callbacks.iter().filter(|_| is_whole) {
            let part = &self.trace.by_target[&callback.target];
            add(&part.calls, false);
            add(&part.by_address, true);
        }
        found
    }

    /// The code of a function of the program: one symbol for each instance of a generic
    /// function, and none when nothing uses it. For an `async fn`, it is the code that runs
    /// the body: the code that makes the frame belongs to the callers.
    pub fn code_of(&self, function: SymbolId) -> impl Iterator<Item = (&str, &Instance)> + '_ {
        let instances = self.instances.iter();
        instances
            .filter(move |(_, instance)| instance.function == function)
            .map(|(symbol, instance)| (symbol.as_str(), instance))
    }

    /// The function of the program that `symbol` is the code of, and its types. None for
    /// code that the compiler adds.
    pub fn instance_of(&self, symbol: &str) -> Option<&Instance> {
        self.instances.get(symbol)
    }

    /// All reasons for `unknown` in the program.
    pub fn reasons(&self) -> impl Iterator<Item = &Unknown> + '_ {
        self.ways.keys().filter_map(|fact| match fact {
            Fact::Unknown(reason) => Some(reason),
            Fact::Does(_) => None,
        })
    }

    /// The places in the code of `symbol` that have `fact` or lead to it, with a
    /// shortest way from each one.
    pub fn places(&self, symbol: &str, fact: &Fact) -> BTreeMap<Option<Place>, Witness> {
        let mut found: BTreeMap<Option<Place>, Witness> = BTreeMap::new();
        let Some(ways) = self.ways.get(fact) else {
            return found;
        };
        for at in self.own_events(symbol) {
            let event = &self.trace.events[at];
            let does_it = self.facts_at(event, true).contains(fact).then_some(None);
            let callees = self.callees_at(event, true).into_iter();
            let callees = callees.filter(|callee| ways[callee.index()].is_some());
            for node in does_it.into_iter().chain(callees.map(Some)) {
                let way = self.follow(Next { event: at, node }, ways);
                let length = |way: &Witness| way.steps.len() + way.left_out;
                match found.get(&event.place) {
                    Some(known) if length(known) <= length(&way) => {}
                    _ => {
                        found.insert(event.place, way);
                    }
                }
            }
        }
        found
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
        let first = ways[self.node(symbol)?.index()]?;
        Some(self.follow(first, ways))
    }

    fn follow(&self, mut next: Next, ways: &[Option<Next>]) -> Witness {
        let mut steps = Vec::new();
        let mut left_out = 0;
        loop {
            if steps.len() == MOST_STEPS {
                steps.pop();
                left_out += 1;
            }
            steps.push(self.step(next));
            let Some(node) = next.node else {
                return Witness { steps, left_out };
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
    pub fn events<'a>(&'a self, symbol: &str) -> impl Iterator<Item = &'a Event> {
        let events = self.own_events(symbol);
        events.map(|at| &self.trace.events[at])
    }

    fn own_events(&self, symbol: &str) -> impl Iterator<Item = usize> + '_ {
        let events = self
            .functions
            .get(symbol)
            .map(|&function| &self.own_events[function]);
        events.into_iter().flatten().copied()
    }
}

fn facts(costs: &Costs) -> impl Iterator<Item = Fact> + '_ {
    let operations = costs.operations.keys().copied().map(Fact::Does);
    operations.chain(costs.unknown.iter().cloned().map(Fact::Unknown))
}
