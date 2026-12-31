//! The attributes that promise what a function never does, together with everything
//! that it calls: `#[no_alloc]` (`E1382`), `#[no_copy]` (`E1383`), `#[no_rc]` (`E1384`)
//! and `#[no_panic]` (`E1390`).
//!
//! A place that can do the work breaks the promise. A place whose work the compiler
//! does not know breaks it too, as "not proven" (`E1385`). The rules are in
//! `docs/adr/0004-cost-model.md`.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Serialize;

use crate::ast::Attribute;
use crate::checks::{entry, PlaceEntry};
use crate::codegen::{ArtifactKind, Instance, PANIC_IF_EMPTY, PANIC_OF_EMPTY_PLACE};
use crate::contracts::places::Kind;
use crate::diagnostics::{Diagnostic, DiagnosticSpan, Lines};
use crate::driver::FrontendOutput;
use crate::ir;
use crate::ownership::NO_SHARE;
use crate::package_loader::{source_text, Sources};
use crate::panic_setting;
use crate::span::Span;
use crate::type_names::{shown, written};

use super::llvm::{Place, Source};
use super::model::{Operation, Unknown};
use super::panics::{self, Panics};
use super::summary::{Fact, Step, Summaries, Witness};
use super::Settings;

/// A place for which the promise is not proven, and a generic function without code.
const NOT_PROVEN: &str = "E1385";
/// A value gets a second owner in a function with `#[no_share]`.
const SHARED: &str = "E1372";
/// The names of the functions of the runtime start like this.
const RUNTIME: &str = "aic_rt_";
/// The attribute is in a wrong place, has arguments, or is there twice.
pub const MISPLACED: &str = "E1386";

/// A promise about a function and everything that it calls.
#[derive(Debug)]
pub struct Contract {
    /// The attribute, without `#[` and `]`.
    pub attribute: &'static str,
    code: &'static str,
    forbidden: &'static [Operation],
    /// What the function never does, after "can".
    work: &'static str,
    /// Why each call of an `async fn` breaks the promise: the code that makes the frame is
    /// a part of the caller.
    frame: Option<&'static str>,
    repair: &'static str,
}

pub const CONTRACTS: &[Contract] = &[
    Contract {
        attribute: "no_alloc",
        code: "E1382",
        forbidden: &[Operation::Allocate, Operation::Reallocate],
        work: "allocate memory",
        frame: Some("each call of an `async fn` asks for memory for its frame"),
        repair: "let the caller make the value and hand it over, or take the attribute away",
    },
    Contract {
        attribute: "no_copy",
        code: "E1383",
        forbidden: &[Operation::Copy, Operation::Detach],
        work: "copy the contents of a value",
        frame: None,
        repair: "read the value where it is, or hand it over, or take the attribute away",
    },
    Contract {
        attribute: "no_rc",
        code: "E1384",
        forbidden: &[
            Operation::Retain,
            Operation::Release,
            Operation::CrossThread,
        ],
        work: "change how many owners a value has",
        frame: Some("each call of an `async fn` makes a frame, which goes away at the end"),
        repair: "let the caller keep the value and only read it here, or take the attribute away",
    },
    Contract {
        attribute: "no_panic",
        code: "E1390",
        forbidden: &[Operation::Panic],
        work: "panic",
        frame: None,
        repair: "use a function that returns an error, call it inside of `panic.catch`, or take \
                 the attribute away",
    },
];

impl Contract {
    fn is_about_panics(&self) -> bool {
        self.forbidden == [Operation::Panic]
    }
}

/// An attribute about costs, and whether the program keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Promise {
    /// `no_alloc`, `no_copy`, `no_rc` or `no_share`.
    pub attribute: &'static str,
    pub status: PromiseStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PromiseStatus {
    Kept,
    Broken,
    /// The function runs code that the compiler does not know. This is an error too.
    NotProven,
    /// The program has no code for the function, or other errors hide the answer.
    NotChecked,
}

impl PromiseStatus {
    pub fn words(self) -> &'static str {
        match self {
            PromiseStatus::Kept => "kept",
            PromiseStatus::Broken => "broken",
            PromiseStatus::NotProven => "not proven",
            PromiseStatus::NotChecked => "not checked",
        }
    }
}

/// The error of a promise that the program breaks, or that is not proven. Everything else
/// about the program is right.
pub fn is_about_promise(diagnostic: &Diagnostic) -> bool {
    diagnostic.code == SHARED || is_about_contract(diagnostic)
}

fn is_about_contract(diagnostic: &Diagnostic) -> bool {
    let mut codes = CONTRACTS.iter().map(|contract| contract.code);
    diagnostic.code == NOT_PROVEN || codes.any(|code| code == diagnostic.code)
}

/// The promises of a function of `file`, with what the check of the program said about
/// them in `diagnostics`. `has_code`: the program has code for the function.
pub fn promises(
    function: &ir::Function,
    file: &str,
    diagnostics: &[Diagnostic],
    has_code: bool,
) -> Vec<Promise> {
    let errors: Vec<&Diagnostic> = diagnostics.iter().filter(|it| it.is_error()).collect();
    let status_of = |contract: &Contract, attr: Span| {
        let is_here = |error: &&&Diagnostic| {
            let mut spans = error.spans.iter();
            spans.any(|it| it.file == file && (it.start, it.end) == (attr.start, attr.end))
        };
        let mut codes = errors.iter().filter(is_here).map(|error| &*error.code);
        if codes.clone().any(|code| code == contract.code) {
            PromiseStatus::Broken
        } else if codes.any(|code| code == NOT_PROVEN) {
            PromiseStatus::NotProven
        } else if !has_code || !errors.iter().all(|error| is_about_contract(error)) {
            PromiseStatus::NotChecked
        } else {
            PromiseStatus::Kept
        }
    };
    let contracts = contracts_of(&function.attrs);
    let contracts = contracts.map(|(contract, attr)| Promise {
        attribute: contract.attribute,
        status: status_of(contract, attr.span),
    });
    // The check of the second owners reads the source, so it needs no code.
    let around = function.span;
    let is_shared = |error: &&Diagnostic| {
        let first = error.spans.first();
        error.code == SHARED
            && first.is_some_and(|it| {
                it.file == file && around.start <= it.start && it.end <= around.end
            })
    };
    let mut attributes = function.attrs.iter();
    let no_share = attributes
        .any(|attr| attr.name == NO_SHARE)
        .then(|| Promise {
            attribute: NO_SHARE,
            status: if errors.iter().any(is_shared) {
                PromiseStatus::Broken
            } else if errors.iter().all(|error| is_about_promise(error)) {
                PromiseStatus::Kept
            } else {
                PromiseStatus::NotChecked
            },
        });
    contracts.chain(no_share).collect()
}

/// Whether `operation` is work that a contract can forbid. The others go with one of
/// these, or only read a count.
pub fn is_judged(operation: &str) -> bool {
    let mut forbidden = CONTRACTS.iter().flat_map(|contract| contract.forbidden);
    forbidden.any(|it| it.name() == operation)
}

/// The contracts of a function, with their attributes.
fn contracts_of(attrs: &[Attribute]) -> impl Iterator<Item = (&'static Contract, &Attribute)> + '_ {
    CONTRACTS.iter().filter_map(|contract| {
        let attr = attrs.iter().find(|attr| attr.name == contract.attribute)?;
        Some((contract, attr))
    })
}

/// The names of the contracts of a function, such as `no_alloc`.
pub fn names(attrs: &[Attribute]) -> impl Iterator<Item = String> + '_ {
    contracts_of(attrs).map(|(contract, _)| contract.attribute.to_string())
}

/// Also `no_share`, which promises something about the function alone.
pub fn all_names(attrs: &[Attribute]) -> impl Iterator<Item = String> + '_ {
    let no_share = attrs.iter().find(|attr| attr.name == NO_SHARE);
    names(attrs).chain(no_share.map(|attr| attr.name.clone()))
}

/// The contracts as they are written before a signature: `#[no_alloc] `. Empty without
/// one.
pub fn written_before_signature(attrs: &[Attribute]) -> String {
    names(attrs).map(|name| format!("#[{name}] ")).collect()
}

/// The functions with code that can have a contract. The methods that a trait declares
/// are not among them: a default body is a function of its own.
fn functions(item: &ir::Item) -> &[ir::Function] {
    match item {
        ir::Item::Function(_) | ir::Item::Impl(_) => item.functions(),
        _ => &[],
    }
}

/// Whether the program has a function with a contract. Without one, nothing has to be
/// analyzed.
pub fn is_used(program: &ir::Program) -> bool {
    let mut functions = program.items.iter().flat_map(functions);
    functions.any(|function| contracts_of(&function.attrs).next().is_some())
}

/// The errors of the functions with a contract, for one kind of build, and a warning for
/// each generic function of the package that nothing uses: it has no code, so nothing
/// checked its promise. The program must have no errors. The files in `sources` have the
/// text there.
pub fn check(front: &FrontendOutput, settings: &Settings, sources: &Sources) -> Vec<Diagnostic> {
    check_and_keep(front, settings, sources).0
}

/// Like [`check`], with the costs of the program when a promise needs them.
pub(crate) fn check_and_keep(
    front: &FrontendOutput,
    settings: &Settings,
    sources: &Sources,
) -> (Vec<Diagnostic>, Option<Summaries>) {
    let functions = || front.ir.items.iter().flat_map(functions);
    let has = |is_about_panics: bool| {
        let mut contracts = functions().flat_map(|function| contracts_of(&function.attrs));
        contracts.any(|(contract, _)| contract.is_about_panics() == is_about_panics)
    };
    // The code generator can refuse the program. Then a build fails with these errors.
    let mut found = Vec::new();
    let mut costs = None;
    if has(false) {
        match super::analyze_with_sources(front, settings, sources) {
            Ok(summaries) => {
                found.extend(judge(front, settings, sources, &summaries, None));
                costs = Some(summaries);
            }
            Err(diagnostics) => return (diagnostics, None),
        }
    }
    if has(true) {
        match panics::analyze(front, settings, sources) {
            Ok(panics) => {
                let summaries = &panics.summaries;
                found.extend(judge(front, settings, sources, summaries, Some(&panics)));
            }
            Err(diagnostics) => return (diagnostics, None),
        }
    }
    (found, costs)
}

/// The answers for the promises about panics when there are `panics`, or for all others.
fn judge(
    front: &FrontendOutput,
    settings: &Settings,
    sources: &Sources,
    summaries: &Summaries,
    panics: Option<&Panics>,
) -> Vec<Diagnostic> {
    let modules = front.module_files.iter();
    let own_files = front.package_items();
    let own_files = own_files.map(|(at, _)| front.file_of_item(at));
    let mut report = Report {
        summaries,
        panics,
        is_library: settings.artifact != ArtifactKind::Exe,
        modules: modules
            .map(|(module, file)| (file.as_str(), module.as_str()))
            .collect(),
        own_files: own_files.collect(),
        sources,
        texts: HashMap::new(),
        diagnostics: Vec::new(),
    };
    let items = front.package_items();
    let own = items.flat_map(|(at, _)| front.ir.items[at].functions());
    let own = own.chain(front.package_functions_of_traits());
    let own: BTreeSet<ir::SymbolId> = own.map(|function| function.symbol).collect();
    for (at, item) in front.ir.items.iter().enumerate() {
        for function in functions(item) {
            let contracts = contracts_of(&function.attrs);
            for (contract, attr) in
                contracts.filter(|(contract, _)| contract.is_about_panics() == panics.is_some())
            {
                let marked = Marked {
                    contract,
                    attr: attr.span,
                    name: written(&function.name).into_owned(),
                    file: front.file_of_item(at),
                };
                let frame = contract.frame.filter(|_| function.is_async);
                if let Some(frame) = frame {
                    let diagnostic = marked.in_each_call(frame, function.span);
                    report.diagnostics.push(diagnostic);
                }
                if summaries.code_of(function.symbol).next().is_some() {
                    report.judge(&marked, function.symbol);
                } else if own.contains(&function.symbol) && frame.is_none() {
                    report.diagnostics.push(marked.without_code());
                }
            }
        }
    }
    report.diagnostics
}

/// A function with a contract.
struct Marked<'a> {
    contract: &'static Contract,
    attr: Span,
    name: String,
    file: &'a str,
}

impl Marked<'_> {
    /// Each call of an `async fn` breaks the promise, because of `frame`.
    fn in_each_call(&self, frame: &str, function: Span) -> Diagnostic {
        let message = self.broken("");
        let head = Span::new(function.start, function.start);
        let mut diagnostic =
            Diagnostic::error(self.contract.code, message, self.file, head).with_label(frame);
        diagnostic.spans.push(self.promise());
        diagnostic.with_help(
            "write the attribute before the functions that the `async fn` calls, and not \
                 before the `async fn`",
        )
    }

    /// The last span of each error.
    fn promise(&self) -> DiagnosticSpan {
        DiagnosticSpan {
            file: self.file.to_string(),
            start: self.attr.start,
            end: self.attr.end,
            label: Some("this is the promise".to_string()),
            ..DiagnosticSpan::default()
        }
    }

    fn broken(&self, when: &str) -> String {
        let Contract {
            attribute, work, ..
        } = self.contract;
        let name = &self.name;
        format!("`{name}` is marked `#[{attribute}]`, and it can {work}{when}")
    }

    fn without_code(&self) -> Diagnostic {
        let message = format!(
            "`{}` is marked `#[{}]`, and nothing checked this: the program does not use the \
             function, so there is no code for it",
            self.name, self.contract.attribute
        );
        Diagnostic::warning(NOT_PROVEN, message, self.file, self.attr)
            .with_help("call the function, for example in a `#[test]` function")
    }
}

struct Report<'a> {
    summaries: &'a Summaries,
    panics: Option<&'a Panics>,
    is_library: bool,
    /// The module of each file, without the file of the program.
    modules: BTreeMap<&'a str, &'a str>,
    /// The files of the package of the program.
    own_files: BTreeSet<&'a str>,
    sources: &'a Sources,
    texts: HashMap<String, Option<String>>,
    diagnostics: Vec<Diagnostic>,
}

impl Report<'_> {
    /// Reports each place in the function that can do the work, and each one whose work
    /// is not known. A place counts once, also when several instances have it.
    fn judge(&mut self, marked: &Marked, function: ir::SymbolId) {
        let summaries = self.summaries;
        let does = marked.contract.forbidden.iter().copied().map(Fact::Does);
        let does: Vec<Fact> = does.collect();
        let unknown = summaries.reasons().cloned().map(Fact::Unknown);
        let unknown: Vec<Fact> = unknown.collect();
        for facts in [does, unknown] {
            type Found<'f> = (Fact, Witness, &'f str, &'f Instance);
            let mut found: BTreeMap<Option<Place>, Found> = BTreeMap::new();
            for (symbol, instance) in summaries.code_of(function) {
                for fact in &facts {
                    for (place, witness) in summaries.places(symbol, fact) {
                        let first = || (fact.clone(), witness, symbol, instance);
                        found.entry(place).or_insert_with(first);
                    }
                }
            }
            for (fact, witness, symbol, instance) in found.into_values() {
                let mut diagnostic = self.diagnostic(marked, &fact, &witness, instance);
                let because_of = self.panics.and_then(|panics| panics.because_of(symbol));
                if let Some(method) = because_of {
                    diagnostic = diagnostic.with_help(format!(
                        "`{method}` can panic. Two panics at the same time end the program, so \
                         `panic.catch` and a task do not stop this one"
                    ));
                }
                self.diagnostics.push(diagnostic);
            }
        }
    }

    fn diagnostic(
        &mut self,
        marked: &Marked,
        fact: &Fact,
        witness: &Witness,
        instance: &Instance,
    ) -> Diagnostic {
        let Marked { contract, name, .. } = marked;
        let when = when(instance);
        let (code, message) = match fact {
            Fact::Does(_) => (contract.code, marked.broken(&when)),
            Fact::Unknown(_) => (
                NOT_PROVEN,
                format!(
                    "not proven: `{name}` is marked `#[{}]`, and the compiler does not know \
                     whether it can {}{when}",
                    contract.attribute, contract.work
                ),
            ),
        };
        let mut spans = witness.steps.iter().enumerate().map(|(at, step)| {
            let label = match witness.steps.get(at + 1) {
                Some(next) => self.label_of_call(step, next, at, witness),
                None => self.label_of_work(step, fact),
            };
            self.span(step, label)
        });
        let first = spans.next().expect("a way has a step");
        let mut diagnostic = Diagnostic::error(code, message, &first.file, Span::new(0, 0));
        diagnostic.spans = std::iter::once(first).chain(spans).collect();
        diagnostic.spans.push(marked.promise());
        let last = witness.steps.last().expect("a way has a step");
        diagnostic = match (fact, self.open_place(last)) {
            (Fact::Unknown(reason), _) => diagnostic.with_help(repair(reason)),
            (Fact::Does(_), Some((kind, place))) => {
                let is_own = self.own_files.contains(last.source.file.as_str());
                with_place(diagnostic, kind, &place).with_help(match is_own {
                    true => panic_setting::repair(kind, place.detail),
                    false => contract.repair,
                })
            }
            (Fact::Does(Operation::Panic), None) => diagnostic.with_help(self.panic_at(last).1),
            (Fact::Does(_), None) => diagnostic.with_help(contract.repair),
        };
        if self.is_library && self.panics.is_none() {
            diagnostic = diagnostic.with_help(
                "this is the answer for an object file or a library: C code can call each `pub` \
                 function, so it owns its parameters. `liyana check` judges an executable",
            );
        }
        diagnostic
    }

    /// The label of a step that leads to the next one.
    fn label_of_call(&mut self, step: &Step, next: &Step, at: usize, witness: &Witness) -> String {
        let callee = match next.source.function.as_str() {
            "closure" => "a closure".to_string(),
            _ => format!("`{}`", self.name(&next.source, &step.source)),
        };
        let what = match self.is_end_of_block(step) {
            true => format!("a value goes away here, and that runs {callee}"),
            false => format!("this can run {callee}"),
        };
        let is_gap = witness.left_out > 0 && at + 2 == witness.steps.len();
        match (is_gap, step.in_loop) {
            (true, _) => format!("{what}, after {} more calls", witness.left_out),
            (false, true) => format!("{what}, on each turn of a loop"),
            (false, false) => what,
        }
    }

    /// The place without a proof where a panic starts.
    fn open_place(&mut self, step: &Step) -> Option<(Kind, PlaceEntry)> {
        let panics = self.panics?;
        let file = &step.source.file;
        let (start, _) = self.at(step)?;
        let place = panics.open_place(file, start)?.clone();
        let module = self.modules.get(file.as_str()).copied();
        let text = self.text(file)?;
        let kind = place.kind;
        Some((kind, entry(place, 0, None, text, &Lines::new(text), module)))
    }

    /// The label and the help for a panic that starts at no place of the list of `contracts::places`.
    fn panic_at(&mut self, step: &Step) -> (&'static str, &'static str) {
        if [PANIC_IF_EMPTY, PANIC_OF_EMPTY_PLACE].contains(&step.callee.as_str()) {
            (
                "an earlier panic can leave this `Box`, closure or `dyn` value empty, and this stops \
                 the program",
                "a `drop` method, or a lock after `clear_panic`, can show a value that a panic left in \
                 the middle of a change; keep a value without a `Box`, a closure and `dyn` there",
            )
        } else if self.is_clause_of_async(step) {
            (
                "the `requires` clause of an `async fn` is a check when the call runs, and no call \
                 has a proof for it",
                "move the clause to a function without `async`, and let the `async fn` call it with \
                 a value that it compared",
            )
        } else if step.callee.starts_with(RUNTIME) {
            (
                "the runtime can panic here",
                "use a function that returns an error, or take the attribute away",
            )
        } else {
            (
                "this runs a function with a `requires` clause, and nothing proves the clause here",
                "write a closure with the call, which checks the clause: `|n| f(n)`",
            )
        }
    }

    fn is_clause_of_async(&mut self, step: &Step) -> bool {
        let start = self.at(step).map(|(start, _)| start);
        start
            .zip(self.panics)
            .is_some_and(|(start, panics)| panics.is_clause_of_async(&step.source.file, start))
    }

    /// The label of the place that does the work, or that nobody knows.
    fn label_of_work(&mut self, step: &Step, fact: &Fact) -> String {
        if let (Fact::Does(Operation::Panic), Some((kind, place))) = (fact, self.open_place(step)) {
            return panic_setting::message(kind, &place);
        }
        if *fact == Fact::Does(Operation::Panic) {
            return self.panic_at(step).0.to_string();
        }
        let what = match fact {
            Fact::Does(operation) => {
                let events = self.summaries.events(&step.symbol);
                let events =
                    events.filter(|event| event.place == step.place && event.callee == step.callee);
                let all = events.flat_map(|event| event.costs.operations.keys());
                let is_release = !step.callee.starts_with(RUNTIME);
                text_of(*operation, &all.copied().collect(), is_release)
            }
            Fact::Unknown(reason) => text_of_unknown(reason),
        };
        match (step.in_loop, step.callee.starts_with(RUNTIME)) {
            (true, true) => format!("{what}, on each turn of a loop (`{}`)", step.callee),
            (true, false) => format!("{what}, on each turn of a loop"),
            (false, true) => format!("{what} (`{}`)", step.callee),
            (false, false) => what,
        }
    }

    /// The name of a function, with its module when it is in another file than `from`.
    fn name(&self, function: &Source, from: &Source) -> String {
        match self.modules.get(function.file.as_str()) {
            Some(module) if function.file != from.file => {
                let module = module.rsplit('.').next().unwrap_or(module);
                format!("{module}.{}", function.function)
            }
            _ => function.function.clone(),
        }
    }

    fn text(&mut self, file: &str) -> Option<&str> {
        if !self.texts.contains_key(file) {
            let text = source_text(self.sources, file);
            self.texts.insert(file.to_string(), text);
        }
        self.texts[file].as_deref()
    }

    /// The offset of the place of a step, and the text that starts there.
    fn at(&mut self, step: &Step) -> Option<(usize, &str)> {
        // Code without a place belongs to the line of the function.
        let (line, column) = step.place.unwrap_or((step.source.line, 1));
        let text = self.text(&step.source.file)?;
        let lines = text.split_inclusive('\n').take(line - 1);
        let offset = lines.map(str::len).sum::<usize>() + column - 1;
        Some((offset, text.get(offset..)?))
    }

    fn is_end_of_block(&mut self, step: &Step) -> bool {
        self.at(step).is_some_and(|(_, text)| text.starts_with('}'))
    }

    fn span(&mut self, step: &Step, label: String) -> DiagnosticSpan {
        let (start, end) = match self.at(step) {
            Some((start, text)) => (start, start + length_of_name(text)),
            None => (0, 0),
        };
        DiagnosticSpan {
            file: step.source.file.clone(),
            start,
            end,
            label: Some(label),
            ..DiagnosticSpan::default()
        }
    }
}

/// What the compiler does not know at the place of a panic, and what helps.
fn with_place(mut diagnostic: Diagnostic, kind: Kind, place: &PlaceEntry) -> Diagnostic {
    for (what, texts) in [
        ("not proved", &place.missing),
        ("the compiler knows", &place.known),
    ] {
        // For `panic("..")` there is nothing to prove.
        if !texts.is_empty() && kind != Kind::Panic {
            diagnostic = diagnostic.with_help(format!("{what}: {}", texts.join("; ")));
        }
    }
    if !place.relies_on.is_empty() {
        let names = place.relies_on.iter().map(|name| format!("`{name}`"));
        let names = names.collect::<Vec<_>>().join(", ");
        diagnostic = diagnostic.with_help(format!(
            "the proof counts on the invariant of {names}, and a program that uses this package \
             can break it"
        ));
    }
    diagnostic
}

/// ` when `T` is `String``, for an instance of a generic function.
fn when(instance: &Instance) -> String {
    let types = instance.type_arguments.iter();
    let types: Vec<String> = types
        .map(|(name, ty)| format!("`{name}` is `{}`", shown(ty)))
        .collect();
    match types.is_empty() {
        true => String::new(),
        false => format!(" when {}", types.join(" and ")),
    }
}

/// What a place does that does `operation`, together with `all` of its operations.
fn text_of(operation: Operation, all: &BTreeSet<Operation>, is_release: bool) -> String {
    let text = match operation {
        Operation::Allocate | Operation::Reallocate => match all.contains(&Operation::Bookkeeping) {
            true if is_release => {
                "a value goes away here, and nobody knows how many values are inside of each \
                 other: the list of those that wait can ask for memory"
            }
            true => "the runtime can ask for memory for a list of its own here",
            false if all.contains(&Operation::Reallocate) => {
                "this asks for memory when the value grows or has a second owner"
            }
            false if all.contains(&Operation::Detach) => {
                "this asks for memory when the value has a second owner: it copies the value then"
            }
            false => "this can ask for memory",
        },
        Operation::Copy | Operation::Detach => match all.contains(&Operation::Detach) {
            true => "this copies the value when it has a second owner",
            false => "this makes a copy",
        },
        Operation::Retain => "this can give a value one more owner",
        Operation::Release => "a value loses an owner here",
        Operation::CrossThread => "another thread gets a value here",
        Operation::Panic => "this can panic",
        // No promise forbids the others.
        Operation::Free | Operation::CheckUnique | Operation::Bookkeeping => operation.name(),
    };
    text.to_string()
}

fn text_of_unknown(reason: &Unknown) -> String {
    match reason {
        Unknown::FunctionValue => {
            "this runs a function value, and code that the compiler does not see can make one"
                .to_string()
        }
        Unknown::Contents => {
            "what is inside of this value can come from code that the compiler does not see"
                .to_string()
        }
        Unknown::Extern(function) => format!("this calls the C function `{function}`"),
        Unknown::Library(function) => {
            format!("this calls `{function}` of the system or of a C library")
        }
        Unknown::Runtime(function) => {
            format!("the compiler cannot follow the C code of the runtime: `{function}`")
        }
        Unknown::Host => "the host does this on `wasm32`".to_string(),
        Unknown::NoInstance => "there is no code for this function".to_string(),
    }
}

fn repair(reason: &Unknown) -> &'static str {
    match reason {
        Unknown::FunctionValue | Unknown::Contents => {
            "in a program without `main`, in a library and with C code that calls the package, \
             such a value can come from outside: call a function by its name, or take the \
             attribute away"
        }
        Unknown::Extern(_) | Unknown::Library(_) | Unknown::Runtime(_) => {
            "the compiler does not look into C code: do this work outside of the function, or \
             take the attribute away"
        }
        Unknown::Host => "judge the function in a build for another target",
        Unknown::NoInstance => "call the function",
    }
}

/// The length of the path at the start of `text`, such as `lines` or `vec.push`, or of
/// one character.
fn length_of_name(text: &str) -> usize {
    let name = |text: &str| {
        let end = text.find(|c: char| !c.is_alphanumeric() && c != '_');
        end.unwrap_or(text.len())
    };
    let mut length = name(text);
    if length == 0 {
        return text.chars().next().map_or(0, char::len_utf8);
    }
    loop {
        let rest = &text[length..];
        let separator = ["::", "."].into_iter().find(|it| rest.starts_with(it));
        let Some(separator) = separator else {
            return length;
        };
        match name(&rest[separator.len()..]) {
            0 => return length,
            more => length += separator.len() + more,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::length_of_name;

    #[test]
    fn a_span_covers_the_path_at_a_place() {
        for (text, length) in [
            ("vec.push(lines, 1)", 8),
            ("Order::new(1)", 10),
            ("lines[0]", 5),
            ("0..9", 1),
            ("é + 1", 2),
            ("\"é\"", 1),
            ("}", 1),
            ("", 0),
        ] {
            assert_eq!(length_of_name(text), length, "{text}");
        }
    }
}
