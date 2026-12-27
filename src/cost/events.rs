//! The operations of a program, each with its place in the source.

use std::collections::{BTreeMap, BTreeSet};

use crate::codegen::BOX_OWN;

use super::calls::{Callback, Calls, Reached, Subject, Target};
use super::llvm::{Call, Callee, Function, Module, Place, Source};
use super::model::{Costs, Operation};
use super::runtime::Runtime;

/// Why the code at a place exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    /// An expression or a statement.
    Source,
    /// The end of a block: its result gets an owner, and its locals go away.
    ScopeEnd,
    /// The start of a function: a closure reads what it keeps, and the checks of
    /// `requires` release their values.
    Entry,
    /// The frame of an `async fn`: its poll, drop and copy functions.
    AsyncFrame,
    /// A function that adapts another one.
    Wrapper,
}

impl Origin {
    pub fn name(self) -> &'static str {
        match self {
            Origin::Source => "source",
            Origin::ScopeEnd => "scope_end",
            Origin::Entry => "entry",
            Origin::AsyncFrame => "async_frame",
            Origin::Wrapper => "wrapper",
        }
    }
}

/// One call in the code of a function that costs something, or that leads to
/// other functions of the source.
#[derive(Debug, Clone)]
pub struct Event {
    /// The name of the function in the generated text: one for each instance.
    pub symbol: String,
    pub source: Source,
    pub origin: Origin,
    /// `None` for code that the compiler adds.
    pub place: Option<Place>,
    /// What the code calls.
    pub callee: String,
    pub costs: Costs,
    /// The functions of the source that run in this call, by `symbol`. When they call
    /// a function in one of their parameters, that function is in `by_address`.
    pub calls: BTreeSet<String>,
    /// The functions of the source that run through an address, by `symbol`. Nobody
    /// knows their arguments.
    pub by_address: BTreeSet<String>,
    /// The functions in parameters of `symbol` that run in this call.
    pub callbacks: BTreeSet<Callback>,
    pub in_loop: bool,
}

/// The code of a program, as far as it costs something.
#[derive(Debug, Clone)]
pub struct Trace {
    pub events: Vec<Event>,
    /// The functions of the source that the program can call, by `symbol`, also those
    /// without an event. What a function of the compiler does is in the events of its
    /// callers.
    pub functions: BTreeMap<String, Source>,
    /// What can run as each of the targets in `callbacks`.
    pub by_target: BTreeMap<Target, Part>,
    /// Code whose origin the model does not know.
    pub problems: Vec<String>,
}

/// What a function that the compiler adds does, with everything it calls up to the
/// next function of the source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Part {
    pub costs: Costs,
    pub calls: BTreeSet<String>,
    pub by_address: BTreeSet<String>,
}

impl Part {
    fn join(&mut self, other: &Part, always: bool) {
        self.costs.join(&other.costs, always);
        self.calls.extend(other.calls.iter().cloned());
        self.by_address.extend(other.by_address.iter().cloned());
    }

    /// What a helper does without a call that says so. A change of a box with a second
    /// owner moves to a new cell, which generated code fills.
    fn without_call(helper: &str) -> Self {
        let mut part = Self::default();
        if helper.starts_with(BOX_OWN) {
            part.costs.add(Operation::Detach, false);
        }
        part
    }

    fn is_empty(&self) -> bool {
        self.costs.is_empty() && self.calls.is_empty() && self.by_address.is_empty()
    }
}

struct Reader<'a> {
    module: &'a Module,
    calls: Calls<'a>,
    helpers: BTreeMap<&'a str, Part>,
    /// The functions that panic when a call breaks their `requires` clauses, and the helpers
    /// that call one and say nothing about a proof. Empty in an analysis of costs.
    with_clause: BTreeSet<&'a str>,
}

impl Trace {
    /// `text` is the text that `module` was read from. `is_whole` says that no other code
    /// calls the functions of the module or makes values for them.
    pub fn read(
        module: &Module,
        text: &str,
        runtime: &Runtime,
        subject: Subject,
        is_whole: bool,
    ) -> Self {
        // A helper that no code uses does not count.
        let entries = module.functions.iter().filter(|(name, function)| {
            function.source.is_some() || synthetic_origin(name).is_some()
        });
        let names = module.reachable(entries.map(|(name, _)| name.as_str()));
        let calls = Calls::new(module, text, runtime, subject, is_whole);
        let reader = Reader::new(module, calls);
        let mut trace = Trace {
            events: Vec::new(),
            functions: BTreeMap::new(),
            by_target: BTreeMap::new(),
            problems: Vec::new(),
        };
        let mut covered: BTreeSet<&str> = BTreeSet::new();
        for name in &names {
            if let Some(source) = &module.functions[*name].source {
                trace.functions.insert((*name).to_string(), source.clone());
                reader.read_source_function(name, &mut trace);
            } else if synthetic_origin(name).is_none() {
                continue;
            }
            reader.cover(name, &mut covered);
        }
        for name in &names {
            let part = match reader.helpers.get(name) {
                Some(part) if !part.costs.is_empty() => part,
                _ => continue,
            };
            if let Some(origin) = synthetic_origin(name) {
                trace.events.push(Event {
                    symbol: (*name).to_string(),
                    source: Source {
                        function: (*name).to_string(),
                        file: String::new(),
                        line: 0,
                    },
                    origin,
                    place: None,
                    callee: (*name).to_string(),
                    costs: part.costs.clone(),
                    calls: part.calls.clone(),
                    by_address: part.by_address.clone(),
                    callbacks: BTreeSet::new(),
                    in_loop: false,
                });
            } else if !covered.contains(name) {
                trace.problems.push(format!(
                    "`{name}` does {:?}, and nothing says why",
                    part.costs
                ));
            }
        }
        for event in &trace.events {
            for callback in &event.callbacks {
                if !trace.by_target.contains_key(&callback.target) {
                    let part = reader.with_target(&callback.target);
                    trace.by_target.insert(callback.target.clone(), part);
                }
            }
        }
        trace
    }
}

/// The origin of a function that no place in the source calls.
fn synthetic_origin(name: &str) -> Option<Origin> {
    let is = |prefixes: &[&str]| prefixes.iter().any(|prefix| name.starts_with(prefix));
    if is(&["__aic_async_"]) {
        Some(Origin::AsyncFrame)
    } else if name == "main"
        || name == "main.program"
        || is(&[
            "__aic_spawn_entry_",
            "__aic_catch_body_",
            "__aic_fn_adapter_",
            "aic_dynwrap_",
        ])
    {
        Some(Origin::Wrapper)
    } else {
        None
    }
}

impl<'a> Reader<'a> {
    fn new(module: &'a Module, calls: Calls<'a>) -> Self {
        let mut reader = Self {
            module,
            calls,
            helpers: BTreeMap::new(),
            with_clause: BTreeSet::new(),
        };
        for (name, function) in &module.functions {
            let mut calls = function.blocks.iter().flat_map(|block| &block.calls);
            if calls.any(|call| reader.calls.is_panic_of_caller(call)) {
                reader.with_clause.insert(name);
            }
        }
        // Which calls run each time and which are proved, and what they reach.
        type Known = (bool, bool, Reached);
        let mut open: Vec<(&str, Vec<Known>)> = Vec::new();
        for (name, function) in &module.functions {
            if function.source.is_some() {
                continue;
            }
            reader.helpers.insert(name, Part::default());
            let mut known = Vec::new();
            for (at, block) in function.blocks.iter().enumerate() {
                let always = !block.calls.is_empty() && function.is_on_each_way(0, at);
                for call in &block.calls {
                    known.push((always, call.is_proved, reader.calls.reached(name, call)));
                }
            }
            open.push((name, known));
        }
        loop {
            let mut changed = false;
            for (name, known) in &open {
                let mut next = Part::without_call(name);
                let takes_proof = module.functions[*name].takes_proof;
                for (always, is_proved, reached) in known {
                    next.join(&reader.part(reached, *is_proved || !takes_proof), *always);
                    let passes_on = !takes_proof && !is_proved && reader.has_clause(reached);
                    changed |= passes_on && reader.with_clause.insert(name);
                }
                // A helper that calls its parameter is only the target of an address
                // when the type says so.
                for callback in reader.calls.callbacks(name) {
                    if reader.calls.has_address(name) {
                        next.join(&reader.with_target(&callback.target), false);
                    }
                }
                if reader.helpers[name] != next {
                    reader.helpers.insert(name, next);
                    changed = true;
                }
            }
            if !changed {
                return reader;
            }
        }
    }

    /// Whether a call can break a `requires` clause of what it runs.
    fn has_clause(&self, reached: &Reached) -> bool {
        let mut functions = reached.callee.iter().chain(&reached.by_address);
        functions.any(|function| self.with_clause.contains(function.as_str()))
    }

    /// Follows a call through the functions that the compiler adds.
    fn part(&self, reached: &Reached, is_proved: bool) -> Part {
        let mut part = Part {
            costs: reached.costs.clone(),
            ..Part::default()
        };
        if !is_proved && self.has_clause(reached) {
            part.costs.add(Operation::Panic, false);
        }
        if let Some(callee) = &reached.callee {
            match self.helpers.get(callee.as_str()) {
                Some(helper) => part.join(helper, true),
                None => {
                    part.calls.insert(callee.clone());
                }
            }
        }
        for function in &reached.by_address {
            match self.helpers.get(function.as_str()) {
                Some(helper) => part.join(helper, false),
                None => {
                    part.by_address.insert(function.clone());
                }
            }
        }
        part
    }

    fn with_target(&self, target: &Target) -> Part {
        self.part(&self.calls.with_target(target), target.is_proved)
    }

    /// Notes the helpers that a function uses.
    fn cover(&self, name: &str, covered: &mut BTreeSet<&'a str>) {
        let mut open: Vec<&str> = vec![name];
        let mut is_first = true;
        while let Some(name) = open.pop() {
            if let Some((name, function)) = self.module.functions.get_key_value(name) {
                if !is_first && (function.source.is_some() || !covered.insert(name)) {
                    continue;
                }
                open.extend(function.mentions.iter().map(String::as_str));
            } else if let Some((name, names)) = self.module.constants.get_key_value(name) {
                if covered.insert(name) {
                    open.extend(names.iter().map(String::as_str));
                }
            }
            is_first = false;
        }
    }

    fn read_source_function(&self, name: &str, trace: &mut Trace) {
        let function = &self.module.functions[name];
        let source = function.source.as_ref().expect("a function of the source");
        let mut first_block: BTreeMap<Place, usize> = BTreeMap::new();
        for (at, block) in function.blocks.iter().enumerate() {
            for call in &block.calls {
                if let Some(place) = call.place {
                    first_block.entry(place).or_insert(at);
                }
            }
        }
        for (at, block) in function.blocks.iter().enumerate() {
            for call in &block.calls {
                self.read_call(name, function, source, &first_block, (at, call), trace);
            }
        }
    }

    fn read_call(
        &self,
        name: &str,
        function: &Function,
        source: &Source,
        first_block: &BTreeMap<Place, usize>,
        (at, call): (usize, &Call),
        trace: &mut Trace,
    ) {
        let reached = self.calls.reached(name, call);
        let part = self.part(&reached, call.is_proved);
        if part.is_empty() && reached.callbacks.is_empty() {
            return;
        }
        let callee = match &call.callee {
            Callee::Name(name) => name.clone(),
            Callee::Pointer => "a function value".to_string(),
        };
        let Some(place) = call.place else {
            trace
                .problems
                .push(format!("a call of `{callee}` in `{name}` has no place"));
            return;
        };
        let mut costs = Costs::default();
        costs.join(
            &part.costs,
            function.is_on_each_way(first_block[&place], at),
        );
        trace.events.push(Event {
            symbol: name.to_string(),
            source: source.clone(),
            origin: if place == (source.line, 1) {
                Origin::Entry
            } else {
                Origin::Source
            },
            place: Some(place),
            callee,
            costs,
            calls: part.calls,
            by_address: part.by_address,
            callbacks: reached.callbacks,
            in_loop: function.is_in_loop(at),
        });
    }
}
