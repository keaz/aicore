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
use crate::telemetry;

use calls::Subject;
use events::Trace;
use llvm::Module;
use runtime::Runtime;
use summary::Summaries;

/// The build that an answer is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Profile {
    /// An executable, and `liyana check`.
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
    /// An executable for this computer, which `liyana check` judges.
    pub fn of_program(link: &'a LinkOptions) -> Self {
        Self {
            artifact: ArtifactKind::Exe,
            link,
            is_wasm: false,
        }
    }
}

/// The costs that the check of the promises found (see `contracts`), for a report about the
/// same program. They hold as long as nothing changes the program.
#[derive(Debug)]
pub struct KnownCosts {
    artifact: ArtifactKind,
    link: LinkOptions,
    is_wasm: bool,
    /// The text of the files that were not read from the disk.
    sources: Sources,
    summaries: Summaries,
}

impl KnownCosts {
    pub(crate) fn new(settings: &Settings, sources: &Sources, summaries: Summaries) -> Self {
        Self {
            artifact: settings.artifact,
            link: settings.link.clone(),
            is_wasm: settings.is_wasm,
            sources: sources.clone(),
            summaries,
        }
    }

    /// The costs, when they are those of this build with the same text in all files.
    fn of_build(self, settings: &Settings, sources: &Sources) -> Option<Summaries> {
        let is_same = (self.artifact, &self.link, self.is_wasm)
            == (settings.artifact, settings.link, settings.is_wasm);
        (is_same && self.sources == *sources).then_some(self.summaries)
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
    let lowered = front.lowered_for_analysis(settings.artifact, settings.link, with_code);
    analyze_lowered(front, settings, sources, lowered)
}

fn analyze_lowered(
    front: &FrontendOutput,
    settings: &Settings,
    sources: &Sources,
    lowered: crate::ir::Program,
) -> Result<Summaries, Vec<Diagnostic>> {
    let options = CodegenOptions {
        debug_info: true,
        enums: EnumStorage::FieldPerVariant,
        ..CodegenOptions::default()
    };
    let resolution = Some(&front.resolution);
    // Without `main`, other code calls the functions of the package. C code in an
    // executable calls those that count as exported.
    let is_whole = settings.artifact == ArtifactKind::Exe
        && front.resolution.entry_main().is_some()
        && lowered.ownership.exported.is_empty();
    let CodegenOutput {
        llvm_ir: text,
        instances,
        closures,
    } = emit_llvm_of_sources(lowered, resolution, &front.file, options, sources)?;
    let module = telemetry::timed("cost", "read_code", || Module::read(&text));
    let of_host = settings.is_wasm.then(|| runtime().of_host());
    let runtime = of_host.as_ref().unwrap_or_else(|| runtime());
    let summaries = telemetry::timed("cost", "summaries", || {
        let trace = Trace::read(&module, &text, runtime, Subject::Costs, is_whole);
        Summaries::new(trace).with_instances(instances)
    });
    Ok(summaries.with_closures(closures))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::report::{program_costs, Form, Request};
    use super::*;
    use crate::driver::{
        run_frontend, run_frontend_for_costs, run_on_compiler_stack, FrontendOptions,
    };

    const PROMISES: &str = "import std.io;\nimport std.vec;\n\n\
        #[no_alloc]\nfn last(all: Vec[Int]) -> Int { all[all.len() - 1] }\n\n\
        pub fn apply(change: Fn(Int) -> Int, n: Int) -> Int { change(n) }\n\n\
        fn main() -> Int effects { io } capabilities { io } {\n    \
        print_int(apply(|n| n + last([1, 2]), 3));\n    0\n}\n";

    fn report(front: &mut FrontendOutput, link: &LinkOptions, profile: Profile) -> String {
        let request = Request {
            form: Form::Full,
            function: None,
            declared_at: None,
            profile,
            root: Path::new("/"),
            sources: &ON_DISK,
        };
        let costs = program_costs(front, link, &request).expect("the costs");
        serde_json::to_string_pretty(&costs).expect("JSON")
    }

    #[test]
    fn the_costs_of_the_check_are_those_of_a_new_analysis() {
        let folder = tempfile::tempdir().expect("a folder");
        let path = folder.path().join("main.aic");
        std::fs::write(&path, PROMISES).expect("write the program");
        // Sources uses canonical paths, even when the temporary folder is a symlink.
        let path = path.canonicalize().expect("the path of the program");
        let work = || {
            let options = FrontendOptions::default();
            let load = || run_frontend_for_costs(&path, options, &ON_DISK).expect("the front end");
            let new = || run_frontend(&path).expect("the front end");
            assert!(new().known_costs.is_none(), "only a report needs them");

            let link = LinkOptions::default();
            let mut front = load();
            assert!(front.diagnostics.is_empty(), "{:#?}", front.diagnostics);
            assert!(front.known_costs.is_some());
            let first = report(&mut front, &link, Profile::Program);
            assert!(front.known_costs.is_none(), "the report takes them");
            assert_eq!(first, report(&mut front, &link, Profile::Program));
            assert_eq!(first, report(&mut new(), &link, Profile::Program));

            // The costs of another build are not those of the check: other code can call
            // `apply` with any function.
            let library = report(&mut load(), &link, Profile::Library);
            assert_eq!(library, report(&mut new(), &link, Profile::Library));
            assert_ne!(library, first);
            let other = LinkOptions {
                libs: vec!["other".to_string()],
                ..LinkOptions::default()
            };
            let known = load().known_costs.expect("the costs of the check");
            let of = |known: KnownCosts, link: &LinkOptions, sources: &Sources| {
                known.of_build(&Settings::of_program(link), sources)
            };
            assert!(of(known, &other, &ON_DISK).is_none());
            let known = load().known_costs.expect("the costs of the check");
            assert!(of(known, &link, &ON_DISK).is_some());
            // An editor has another text for the file now.
            let text = PROMISES.replace("fn main", "\n\nfn main");
            let open = Sources::from([(path.clone(), text)]);
            let known = load().known_costs.expect("the costs of the check");
            assert!(of(known, &link, &open).is_none());
            let edited = || run_frontend_for_costs(&path, options, &open).expect("the front end");
            let known = edited().known_costs.expect("the costs of the check");
            assert!(of(known, &link, &ON_DISK).is_none());
            let known = edited().known_costs.expect("the costs of the check");
            assert!(of(known, &link, &open).is_some());
        };
        run_on_compiler_stack("costs", work).expect("a thread");
    }
}
