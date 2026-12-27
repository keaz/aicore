//! What a program costs: the memory that it asks for, the copies and the owners.
//!
//! The model is in `docs/adr/0004-cost-model.md`. [`analyze`] is the one analysis for
//! the checker, the builds and the reports. It reads the code that the compiler gives
//! to LLVM, before LLVM changes it, so its answers do not depend on the optimizer.

pub mod calls;
pub mod compare;
pub mod contracts;
pub mod events;
pub mod evidence;
pub mod llvm;
pub mod model;
pub mod panics;
pub mod places;
mod releases;
pub mod report;
pub mod runtime;
pub mod summary;
pub mod values;

use std::sync::OnceLock;

use crate::codegen::{
    emit_llvm_of_sources, ArtifactKind, CodegenOptions, CodegenOutput, EnumStorage, LinkOptions,
};
use crate::diagnostics::Diagnostic;
use crate::driver::FrontendOutput;
use crate::package_loader::{Sources, ON_DISK};

use calls::Subject;
use events::Trace;
use llvm::Module;
use runtime::Runtime;
use summary::Summaries;

/// The build that an answer is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Profile {
    /// An executable, and `aic check`.
    Program,
    /// An object file or a library for C code.
    Library,
}

impl Profile {
    pub fn of(artifact: ArtifactKind) -> Self {
        match artifact {
            ArtifactKind::Exe => Profile::Program,
            ArtifactKind::Obj | ArtifactKind::Lib => Profile::Library,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Profile::Program => "program",
            Profile::Library => "library",
        }
    }
}

/// What the analysis has to know about the build.
#[derive(Debug, Clone)]
pub struct Settings<'a> {
    pub artifact: ArtifactKind,
    /// C code in the program can call its functions.
    pub link: &'a LinkOptions,
    /// On `wasm32` the host has the runtime, so nobody knows what its functions do.
    pub is_wasm: bool,
}

impl<'a> Settings<'a> {
    /// An executable for this computer, which `aic check` judges.
    pub fn of_program(link: &'a LinkOptions) -> Self {
        Self {
            artifact: ArtifactKind::Exe,
            link,
            is_wasm: false,
        }
    }
}

/// What the functions of the runtime cost. The build script has read their source.
pub fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    let text = include_str!(concat!(env!("OUT_DIR"), "/runtime_costs.txt"));
    RUNTIME.get_or_init(|| Runtime::from_text(text))
}

/// The costs of each function of the program, and of those of its package that nothing
/// calls. The program must have no errors.
pub fn analyze(front: &FrontendOutput, settings: &Settings) -> Result<Summaries, Vec<Diagnostic>> {
    analyze_with_sources(front, settings, &ON_DISK)
}

/// Like [`analyze`], with the text of `sources` for the files that have one there. The
/// places in the answers are places in these texts.
pub fn analyze_with_sources(
    front: &FrontendOutput,
    settings: &Settings,
    sources: &Sources,
) -> Result<Summaries, Vec<Diagnostic>> {
    let with_code = front.package_functions();
    let lowered = front.lowered_with_code(settings.artifact, settings.link, with_code);
    let options = CodegenOptions {
        debug_info: true,
        enums: EnumStorage::FieldPerVariant,
        ..CodegenOptions::default()
    };
    let resolution = Some(&front.resolution);
    let CodegenOutput {
        llvm_ir: text,
        instances,
        closures,
    } = emit_llvm_of_sources(&lowered, resolution, &front.file, options, sources)?;
    let module = Module::read(&text);
    // Without `main`, other code calls the functions of the package. C code in an
    // executable calls those that count as exported.
    let is_whole = settings.artifact == ArtifactKind::Exe
        && front.resolution.entry_main().is_some()
        && lowered.ownership.exported.is_empty();
    let of_host = settings.is_wasm.then(|| runtime().of_host());
    let runtime = of_host.as_ref().unwrap_or_else(|| runtime());
    let trace = Trace::read(&module, &text, runtime, Subject::Costs, is_whole);
    let summaries = Summaries::new(trace).with_instances(instances);
    Ok(summaries.with_closures(closures))
}
