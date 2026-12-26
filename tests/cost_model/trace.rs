//! The operations of a program, each with its place in the source.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use aicore::codegen::{
    emit_llvm_with_resolution_and_options, ArtifactKind, CodegenOptions, LinkOptions,
};
use aicore::diagnostics::Severity;
use aicore::driver::{run_frontend, FrontendOutput};
use aicore::ir;
use aicore::span::Span;

use super::llvm::{Call, Callee, Module, Place, Source};
use super::model::{Costs, Unknown};
use super::runtime::{Runtime, CONTENTS};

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
    /// The functions of the source that run in this call, by `symbol`.
    pub calls: BTreeSet<String>,
    pub in_loop: bool,
}

pub struct Trace {
    pub events: Vec<Event>,
    /// The functions that the program can call.
    pub reachable: BTreeSet<String>,
    /// Code whose origin the model does not know.
    pub problems: Vec<String>,
}

/// A program after the front end, with the text for LLVM.
pub struct Compiled {
    pub front: FrontendOutput,
    pub llvm: String,
}

pub fn compile(file: &Path, artifact: ArtifactKind) -> Result<Compiled, String> {
    let mut front = run_frontend(file).map_err(|err| err.to_string())?;
    let errors: Vec<_> = front
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect();
    if !errors.is_empty() {
        return Err(format!("{errors:#?}"));
    }
    // Fills the list of the values that something keeps.
    front.share_report();
    let lowered = front.lowered_for(artifact, &LinkOptions::default());
    let llvm = emit_llvm_with_resolution_and_options(
        &lowered,
        Some(&front.resolution),
        &file.to_string_lossy(),
        CodegenOptions {
            debug_info: true,
            ..CodegenOptions::default()
        },
    )
    .map_err(|diagnostics| format!("{diagnostics:#?}"))?
    .llvm_ir;
    Ok(Compiled { front, llvm })
}

/// What a function that the compiler adds does, with everything it calls up to
/// the next function of the source.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Summary {
    costs: Costs,
    calls: BTreeSet<String>,
}

struct Reader<'a> {
    module: &'a Module,
    runtime: &'a Runtime,
    helpers: BTreeMap<&'a str, Summary>,
}

impl Trace {
    pub fn read(module: &Module, runtime: &Runtime, entry: Option<&str>) -> Self {
        let reader = Reader::new(module, runtime);
        let reachable: BTreeSet<&str> = match entry {
            Some(entry) => module.reachable(entry),
            None => module.functions.keys().map(String::as_str).collect(),
        };
        let mut trace = Trace {
            events: Vec::new(),
            reachable: reachable.iter().map(|name| (*name).to_string()).collect(),
            problems: Vec::new(),
        };
        let mut covered: BTreeSet<&str> = BTreeSet::new();
        for name in &reachable {
            if module.functions[*name].source.is_some() {
                reader.read_source_function(name, &mut trace);
            } else if synthetic_origin(name).is_none() {
                continue;
            }
            reader.cover(name, &mut covered);
        }
        for name in &reachable {
            let summary = match reader.helpers.get(name) {
                Some(summary) if !summary.costs.is_empty() => summary,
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
                    costs: summary.costs.clone(),
                    calls: summary.calls.clone(),
                    in_loop: false,
                });
            } else if !covered.contains(name) {
                trace.problems.push(format!(
                    "`{name}` does {:?}, and nothing says why",
                    summary.costs
                ));
            }
        }
        trace
    }

    /// Everything that a call of the function `symbol` can do, over all calls.
    pub fn total(&self, symbol: &str) -> Costs {
        let mut costs = Costs::default();
        let mut seen = BTreeSet::new();
        let mut open = vec![symbol.to_string()];
        while let Some(name) = open.pop() {
            if seen.insert(name.clone()) {
                for event in self.events.iter().filter(|event| event.symbol == name) {
                    costs.join(&event.costs, false);
                    open.extend(event.calls.iter().cloned());
                }
            }
        }
        costs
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

/// The routines in a table for the elements of a `Vec` and for a block.
const ELEM_ROUTINES: &[&str] = &["retain", "release", "share", "hand_over", "hold"];

impl<'a> Reader<'a> {
    fn new(module: &'a Module, runtime: &'a Runtime) -> Self {
        let mut reader = Self {
            module,
            runtime,
            helpers: BTreeMap::new(),
        };
        let helpers: Vec<&str> = module
            .functions
            .iter()
            .filter(|(_, function)| function.source.is_none())
            .map(|(name, _)| name.as_str())
            .collect();
        for name in &helpers {
            reader.helpers.insert(name, Summary::default());
        }
        loop {
            let mut changed = false;
            for name in &helpers {
                let mut next = Summary::default();
                let function = &module.functions[*name];
                for (at, block) in function.blocks.iter().enumerate() {
                    let always = function.is_on_each_way(0, at);
                    for call in &block.calls {
                        let summary = reader.summary(call);
                        next.costs.join(&summary.costs, always);
                        next.calls.extend(summary.calls);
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
                let summary = self.summary(call);
                let callee = match &call.callee {
                    Callee::Name(name) => name.clone(),
                    Callee::Pointer => "a function value".to_string(),
                };
                if summary.costs.is_empty() && summary.calls.is_empty() {
                    continue;
                }
                let Some(place) = call.place else {
                    trace
                        .problems
                        .push(format!("a call of `{callee}` in `{name}` has no place"));
                    continue;
                };
                let always = function.is_on_each_way(first_block[&place], at);
                let mut costs = Costs::default();
                costs.join(&summary.costs, always);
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
                    calls: summary.calls,
                    in_loop: function.is_in_loop(at),
                });
            }
        }
    }

    /// What one call does.
    fn summary(&self, call: &Call) -> Summary {
        let mut summary = Summary::default();
        let name = match &call.callee {
            Callee::Name(name) => name.as_str(),
            Callee::Pointer => {
                summary.costs.unknown.insert(Unknown::FunctionValue);
                return summary;
            }
        };
        if Runtime::starts_panic(name) || name.starts_with("llvm.") && !name.contains(".mem") {
            return summary;
        }
        if self.module.functions.contains_key(name) {
            self.join_function(name, true, &mut summary);
            return summary;
        }
        let Some(function) = self.runtime.get(name) else {
            let name = name.to_string();
            summary.costs.unknown.insert(Unknown::Extern(name));
            return summary;
        };
        let has_routine = call
            .arguments
            .iter()
            .any(|argument| self.is_routine(argument));
        if let Some(costs) = Runtime::release_without_routine(name) {
            if call.has_null && !has_routine {
                summary.costs = costs;
                return summary;
            }
        }
        summary.costs.join(&function.costs, true);
        if function.calls_back.is_empty() {
            return summary;
        }
        // The generated code names the routine, or gives null for elements without one.
        let mut has_routine = call.has_null;
        for argument in &call.arguments {
            has_routine |= self.join_routines(argument, &function.calls_back, &mut summary);
        }
        // The routines are in the block, or in the slot of a handle.
        if !has_routine || function.calls_back.contains(CONTENTS) {
            summary.costs.unknown.insert(Unknown::Contents);
        }
        summary
    }

    fn is_routine(&self, name: &str) -> bool {
        self.module.functions.contains_key(name)
            || self.module.constants.contains_key(name)
            || self.runtime.get(name).is_some()
    }

    fn join_function(&self, name: &str, always: bool, summary: &mut Summary) {
        if self.module.functions[name].source.is_some() {
            summary.calls.insert(name.to_string());
        } else if let Some(helper) = self.helpers.get(name) {
            summary.costs.join(&helper.costs, always);
            summary.calls.extend(helper.calls.iter().cloned());
        }
    }

    /// Joins the functions that the runtime can call through an argument: the
    /// function itself, or the routines of a table that it uses.
    fn join_routines(
        &self,
        argument: &str,
        calls_back: &BTreeSet<String>,
        summary: &mut Summary,
    ) -> bool {
        if self.module.functions.contains_key(argument) {
            self.join_function(argument, false, summary);
            return true;
        }
        if let Some(function) = self.runtime.get(argument) {
            summary.costs.join(&function.costs, false);
            return true;
        }
        let Some(names) = self.module.constants.get(argument) else {
            return false;
        };
        let mut found = false;
        for name in names {
            let routine = ELEM_ROUTINES.iter().find(|routine| {
                name.ends_with(&format!(".{routine}")) || name.contains(&format!("_{routine}"))
            });
            if routine.is_none_or(|routine| calls_back.contains(*routine)) {
                found |= self.join_routines(name, calls_back, summary);
            }
        }
        found || !names.is_empty()
    }
}

/// The expressions, statements and blocks of the files of the program.
pub struct Sites {
    pub files: BTreeMap<String, FileSites>,
}

type Range = (usize, usize);

pub struct FileSites {
    text: String,
    /// The expressions and statements.
    spans: BTreeSet<Range>,
    blocks: BTreeSet<Range>,
}

impl Sites {
    pub fn read(front: &FrontendOutput) -> Self {
        let mut items: BTreeMap<String, Vec<ir::Item>> = BTreeMap::new();
        for (module, item) in front.item_modules.iter().zip(&front.ir.items) {
            let file = module
                .as_ref()
                .and_then(|module| front.module_files.get(&module.join(".")).cloned())
                .unwrap_or_else(|| front.file.clone());
            items.entry(file).or_default().push(item.clone());
        }
        let mut empty = front.ir.clone();
        empty.items.clear();
        let mut files = BTreeMap::new();
        for (file, items) in items {
            let mut spans = BTreeSet::new();
            let mut blocks = BTreeSet::new();
            let mut program = ir::Program {
                items,
                ..empty.clone()
            };
            ir::visit_exprs_mut(&mut program, &mut |expr| {
                spans.insert((expr.span.start, expr.span.end));
            });
            ir::visit_blocks_mut(&mut program, &mut |block| {
                blocks.insert((block.span.start, block.span.end));
                let statements = block.stmts.iter().map(|stmt| stmt.span());
                spans.extend(statements.map(|span| (span.start, span.end)));
            });
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let file_sites = FileSites {
                text,
                spans,
                blocks,
            };
            files.insert(file, file_sites);
        }
        Self { files }
    }

    /// The events with a place in this file. Those at the end of a block get
    /// their origin here. An event whose place is nothing is a problem.
    pub fn events<'a>(&self, trace: &'a Trace, file: &str) -> Result<Vec<Event>, String> {
        let sites = &self.files[file];
        let is_of_file =
            |event: &&'a Event| event.place.is_some() && same_file(&event.source.file, file);
        let mut events = Vec::new();
        for event in trace.events.iter().filter(is_of_file) {
            let mut event = event.clone();
            let offset = sites.offset(event.place.expect("a place"));
            let mut starts = sites.spans.range((offset, 0)..=(offset, usize::MAX));
            if event.origin == Origin::Source && starts.next().is_none() {
                event.origin = if sites.blocks.iter().any(|(_, end)| *end == offset + 1) {
                    Origin::ScopeEnd
                } else if sites.blocks.iter().any(|(start, _)| *start == offset) {
                    Origin::Entry
                } else {
                    return Err(format!("nothing in {file} is at the place of {event:?}"));
                };
            }
            events.push(event);
        }
        Ok(events)
    }
}

pub fn same_file(left: &str, right: &str) -> bool {
    left == right
        || std::fs::canonicalize(left)
            .is_ok_and(|left| std::fs::canonicalize(right).is_ok_and(|right| left == right))
}

impl FileSites {
    /// Debug information counts bytes in a line, not characters.
    pub fn offset(&self, place: Place) -> usize {
        let lines = self.text.split_inclusive('\n').take(place.0 - 1);
        lines.map(str::len).sum::<usize>() + place.1 - 1
    }

    pub fn place(&self, offset: usize) -> Place {
        let before = &self.text[..offset];
        let line_start = before.rfind('\n').map_or(0, |at| at + 1);
        (before.matches('\n').count() + 1, offset - line_start + 1)
    }

    /// The events of one function that a decision about the value at `span` was
    /// lowered to: at the smallest expression or statement around it, where the
    /// value is read, or at the end of the block with it as the result.
    pub fn events_of_decision<'a>(&self, span: Span, events: &[&'a Event]) -> Vec<&'a Event> {
        let mut by_offset: BTreeMap<usize, Vec<&Event>> = BTreeMap::new();
        for event in events {
            if let Some(place) = event.place {
                by_offset.entry(self.offset(place)).or_default().push(event);
            }
        }
        let is_around = |start: usize| {
            self.spans
                .range((start, 0)..=(start, usize::MAX))
                .any(|(_, end)| start <= span.start && span.end <= *end)
        };
        let around = by_offset.keys().rev().find(|start| is_around(**start));
        let inside = || {
            by_offset
                .range(span.start..span.end)
                .map(|(at, _)| at)
                .next()
        };
        let at_end = || {
            self.blocks
                .iter()
                .filter(|(start, end)| *start <= span.start && span.end <= *end)
                .min_by_key(|(start, end)| end - start)
                .and_then(|(_, end)| by_offset.get_key_value(&(end - 1)))
                .map(|(at, _)| at)
        };
        around
            .or_else(inside)
            .or_else(at_end)
            .map(|at| by_offset[at].clone())
            .unwrap_or_default()
    }
}
