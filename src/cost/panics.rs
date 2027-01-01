//! The panics that can leave a function, for `#[no_panic]`.
//!
//! The analysis is that of the costs, for other code and with other tables. The code is that
//! of a build with `LIYANA_CHECK_PROOFS=1`: it has each check, and each check says whether the
//! compiler has proved it. A proved one does not count. So the promise uses the same link
//! between a proof and a check that `make proofs-gate` tests with programs that run.
//!
//! The rules are in `docs/reference/contracts.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use crate::codegen::{emit_llvm_of_sources, ArtifactKind, CodegenOptions, EnumStorage};
use crate::contracts::checked_proofs::CheckedProofs;
use crate::contracts::has_empty_places;
use crate::contracts::places::{Place, State};
use crate::diagnostics::Diagnostic;
use crate::driver::FrontendOutput;
use crate::ir;
use crate::package_loader::Sources;
use crate::type_names::written;

use super::calls::Subject;
use super::events::Trace;
use super::llvm::Module;
use super::model::Operation;
use super::runtime::Runtime;
use super::summary::{Fact, Summaries};
use super::Settings;

const PANIC: Fact = Fact::Does(Operation::Panic);

pub(super) struct Panics {
    /// The only operation is [`Operation::Panic`].
    pub(super) summaries: Summaries,
    /// A `drop` method that can panic, and what is true without it: `panic.catch` and a task
    /// stop a panic. Two panics at the same time end the program, so with such a method they
    /// do not count.
    drop: Option<(String, Summaries)>,
    /// The places without a proof, by the file and the start.
    open: BTreeMap<(String, usize), Place>,
    /// The `requires` clauses of `async` functions, by the file and the start. The function
    /// checks them when its frame runs, and there no call can say that they are proved.
    clauses_of_async: BTreeSet<(String, usize)>,
}

impl Panics {
    /// The place without a proof that starts at `start` in `file`.
    pub(super) fn open_place(&self, file: &str, start: usize) -> Option<&Place> {
        self.open.get(&(file.to_string(), start))
    }

    /// Whether the `requires` clause of an `async fn` starts at `start` in `file`.
    pub(super) fn is_clause_of_async(&self, file: &str, start: usize) -> bool {
        self.clauses_of_async.contains(&(file.to_string(), start))
    }

    /// The `drop` method because of which a panic of `symbol` counts.
    pub(super) fn because_of(&self, symbol: &str) -> Option<&str> {
        let (name, without) = self.drop.as_ref()?;
        without
            .witness(symbol, &PANIC)
            .is_none()
            .then_some(name.as_str())
    }
}

/// The panics of each function that has code. The program must have no errors.
pub(super) fn analyze(
    front: &FrontendOutput,
    settings: &Settings,
    sources: &Sources,
) -> Result<Panics, Vec<Diagnostic>> {
    // Other code can make a struct with an invariant that is false.
    let is_whole = settings.artifact == ArtifactKind::Exe
        && front.resolution.entry_main().is_some()
        && front.exported(settings.artifact, settings.link).is_empty();
    let is_proved = |place: &Place| match place.state {
        State::Proved | State::NotReached | State::Counter => true,
        State::WithInvariant => is_whole,
        State::Open => false,
    };
    let mut open = BTreeMap::new();
    let proofs = CheckedProofs::of(front, is_proved, |file, place| {
        let start = (file.to_string(), place.span.start);
        open.entry(start).or_insert(place);
    });
    let with_code = front.package_functions();
    let lowered = front.lowered_with_proofs(settings.artifact, settings.link, with_code, proofs);
    let options = CodegenOptions {
        debug_info: true,
        enums: EnumStorage::FieldPerVariant,
        ..CodegenOptions::default()
    };
    let resolution = Some(&front.resolution);
    let output = emit_llvm_of_sources(lowered, resolution, &front.file, options, sources)?;
    let (text, instances) = (output.llvm_ir, output.instances);
    let module = Module::read(&text);
    let subject = Subject::Panics {
        has_empty_places: has_empty_places(&front.ir),
    };
    let summaries = |runtime: &Runtime| {
        let of_host = settings.is_wasm.then(|| runtime.of_host());
        let runtime = of_host.as_ref().unwrap_or(runtime);
        let trace = Trace::read(&module, &text, runtime, subject, is_whole);
        Summaries::new(trace).with_instances(instances.clone())
    };
    let without = summaries(runtime());
    let drop = drop_methods(&front.ir).find(|method| {
        let mut code = without.code_of(method.symbol);
        code.any(|(symbol, _)| without.witness(symbol, &PANIC).is_some())
    });
    let (summaries, drop) = match drop {
        None => (without, None),
        Some(method) => {
            let name = written(&method.name).into_owned();
            let all = summaries(runtime_without_boundaries());
            (all, Some((name, without)))
        }
    };
    Ok(Panics {
        summaries,
        drop,
        open,
        clauses_of_async: clauses_of_async(front),
    })
}

fn clauses_of_async(front: &FrontendOutput) -> BTreeSet<(String, usize)> {
    let mut found = BTreeSet::new();
    for (at, item) in front.ir.items.iter().enumerate() {
        for function in item.functions().iter().filter(|function| function.is_async) {
            let clause = function.requires.as_ref();
            let start = clause.map(|clause| clause.span.start);
            found.extend(start.map(|start| (front.file_of_item(at).to_string(), start)));
        }
    }
    found
}

/// The methods that run when a value goes away, also during a panic.
fn drop_methods(program: &ir::Program) -> impl Iterator<Item = &ir::Function> {
    let impls = program.items.iter().filter_map(|item| match item {
        ir::Item::Impl(def) => Some(def),
        _ => None,
    });
    let of_drop =
        impls.filter(|def| !def.is_inherent && def.trait_name.rsplit('.').next() == Some("Drop"));
    of_drop.flat_map(|def| &def.methods)
}

/// The panics that leave each function of the runtime. The build script has read its source.
fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    let text = include_str!(concat!(env!("OUT_DIR"), "/runtime_panics.txt"));
    RUNTIME.get_or_init(|| Runtime::from_text(text))
}

/// The same, also with the panics that `panic.catch` and a task stop.
fn runtime_without_boundaries() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    let text = include_str!(concat!(env!("OUT_DIR"), "/runtime_caught_panics.txt"));
    RUNTIME.get_or_init(|| Runtime::from_text(text))
}
