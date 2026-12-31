use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use serde_json::json;

use crate::associated_types;
use crate::ast;
use crate::codegen::{
    compile_with_clang_artifact_with_options, emit_llvm_from_lowered, ArtifactKind, CCode,
    CodegenOptions, CompileOptions, LinkOptions, OptimizationLevel,
};
use crate::contracts::checked_proofs::CheckedProofs;
use crate::contracts::proved_steps::ProvedSteps;
use crate::contracts::{self, lower_with_proofs, VerifiedClauses};
use crate::cost;
use crate::diagnostics::{
    attach_line_columns, attach_positions, short_paths_in, shown_file, Diagnostic, DiagnosticError,
    Severity, SuggestedFix,
};
use crate::ir;
use crate::ir_builder;
use crate::machine_paths;
use crate::ownership;
use crate::package_loader;
use crate::package_loader::{LoadOptions, LoadRequest, PackageLoadResult, Sources, ON_DISK};
use crate::package_workflow::{native_link_config, NativeLinkConfig};
use crate::panic_setting::{self, Product};
use crate::program_tests::{self, Additions};
use crate::project_files::ProjectFile;
use crate::project_root::find_project_root;
use crate::resolver::{self, Resolution};
use crate::source_files::is_source;
use crate::telemetry;
use crate::type_names;
use crate::typecheck::{self, TypecheckOutput};
use crate::unstable;
use crate::work_dir::WorkDir;

pub struct FrontendOutput {
    pub ast: ast::Program,
    pub ir: ir::Program,
    pub resolution: Resolution,
    pub typecheck: TypecheckOutput,
    pub diagnostics: Vec<Diagnostic>,
    pub item_modules: Vec<Option<Vec<String>>>,
    /// Whether the program has tests, which a build leaves out (see [`program_tests`]).
    pub has_tests: bool,
    /// The source file of each module.
    pub module_files: BTreeMap<String, String>,
    /// The traits of the associated types that the program names.
    pub traits_of_paths: associated_types::TraitsOfPaths,
    /// The file of the items without a module.
    pub file: String,
    pub timings: FrontendTimings,
    /// Only from [`run_frontend_for_costs`]. What changes the program has to remove them.
    pub(crate) known_costs: Option<cost::KnownCosts>,
    /// `ir` has the answers of [`ownership::analyze_data`], so nothing has to ask again. What
    /// changes the program has to take this back.
    has_data_analysis: bool,
}

impl FrontendOutput {
    /// The items of the package of the entry file with their modules, and not
    /// those of `std` and of other packages. An index finds the item in `ast`
    /// and in `ir`. The module is empty in a file without a `module` line.
    pub fn package_items(&self) -> impl Iterator<Item = (usize, Option<String>)> + '_ {
        let modules = self.item_modules.iter().take(self.ast.items.len());
        modules.enumerate().filter_map(|(index, module)| {
            let module = module.as_ref().map(|module| module.join("."));
            let is_own = |module: &String| self.resolution.is_module_of_entry_package(module);
            module
                .as_ref()
                .is_none_or(is_own)
                .then_some((index, module))
        })
    }

    /// The path of the file with the item at `index` of the IR.
    pub(crate) fn file_of_item(&self, index: usize) -> &str {
        let module = self.item_modules.get(index).and_then(Option::as_ref);
        let file = module.and_then(|module| self.module_files.get(&module.join(".")));
        file.unwrap_or(&self.file)
    }

    /// The functions and methods of the entry package that are not generic.
    pub fn package_functions(&self) -> BTreeSet<ir::SymbolId> {
        let items = self.package_items();
        let functions = items.flat_map(|(index, _)| self.ir.items[index].functions());
        functions
            .filter(|function| {
                !function.is_extern && !function.is_intrinsic && function.generics.is_empty()
            })
            .map(|function| function.symbol)
            .collect()
    }

    /// The error in the manifest, in the lockfile or in the path because of which the
    /// compiler read no file of the program.
    pub fn package_error(&self) -> Option<DiagnosticError> {
        let [error] = self.diagnostics.as_slice() else {
            return None;
        };
        let file = error.spans.first().map(|span| Path::new(&span.file));
        let is_source = file.is_some_and(is_source);
        let is_of_package = error.code == "E2131" || !is_source;
        let is_alone = self.ast.items.is_empty() && error.is_error();
        (is_alone && is_of_package).then(|| error.clone().into())
    }

    /// The functions with the default bodies and the contracts of the traits of this
    /// package (see `ir_builder::default_methods`).
    pub(crate) fn package_functions_of_traits(&self) -> impl Iterator<Item = &ir::Function> + '_ {
        let modules = self.item_modules.iter().zip(&self.ir.items);
        let generated = modules.skip(self.ast.items.len());
        generated.filter_map(|(module, item)| {
            let module = module.as_ref().map(|module| module.join("."));
            let is_own = |module: &String| self.resolution.is_module_of_entry_package(module);
            let ir::Item::Function(func) = item else {
                return None;
            };
            let is_of_trait = func.default_method.is_function_of_trait();
            (is_of_trait && module.as_ref().is_none_or(is_own)).then_some(func)
        })
    }

    /// What each function does with its parameters, or `None` when the program
    /// has errors.
    pub fn parameter_modes(&self) -> Option<BTreeMap<ir::SymbolId, Vec<ownership::ParameterMode>>> {
        if has_errors(&self.diagnostics) {
            return None;
        }
        Some(match self.has_data_analysis {
            true => ownership::parameter_modes_after_analysis(&self.ir, &self.typecheck),
            false => telemetry::timed("ownership", "analyze_data", || {
                ownership::parameter_modes(&self.ir, &self.typecheck)
            }),
        })
    }

    /// Finds the values of data types that get a second owner (`liyana check
    /// --report-shares`). The program must have no errors: the analysis relies
    /// on resolved calls and checked types.
    pub fn share_report(&mut self) -> Vec<ownership::ShareEntry> {
        self.analyze_data();
        ownership::share_report(&self.ir)
    }

    /// Like [`Self::share_report`], with the shares in all modules of `std`, and the answer
    /// of [`Self::parameter_modes`]. One analysis gives both. The program must have no errors.
    pub fn all_shares_and_modes(
        &mut self,
    ) -> (
        Vec<ownership::ShareEntry>,
        BTreeMap<ir::SymbolId, Vec<ownership::ParameterMode>>,
    ) {
        let (shares, modes, ()) = self.with_report_inputs(|_| ());
        (shares, modes)
    }

    /// Keep the indexes alive across the two independent analyses in a
    /// report, but release them before lowering and building the trace.
    fn with_report_inputs<T>(
        &mut self,
        further: impl FnOnce(&ownership::ReportInputs<'_>) -> T,
    ) -> (
        Vec<ownership::ShareEntry>,
        BTreeMap<ir::SymbolId, Vec<ownership::ParameterMode>>,
        T,
    ) {
        let new = || {
            ownership::ReportInputs::new(
                &self.ir,
                &self.typecheck,
                &self.file,
                &self.item_modules,
                &self.module_files,
            )
        };
        let (inputs, fresh, modes) = if self.has_data_analysis {
            let inputs = new();
            let modes = inputs.modes_after_analysis();
            (inputs, None, modes)
        } else {
            telemetry::timed("ownership", "analyze_data", || {
                let inputs = new();
                let (data, modes) = inputs.all_functions();
                (inputs, Some(data), modes)
            })
        };
        let result = further(&inputs);
        drop(inputs);
        if let Some(data) = fresh {
            self.ir.ownership.data = data;
            self.has_data_analysis = true;
        }
        (ownership::all_shares(&self.ir), modes, result)
    }

    /// Once for each program: the shares and the modes of the parameters need the same
    /// analysis of all functions.
    fn analyze_data(&mut self) {
        if self.has_data_analysis {
            return;
        }
        telemetry::timed("ownership", "analyze_data", || {
            ownership::analyze_data(
                &mut self.ir,
                &self.typecheck,
                &self.file,
                Some(&self.item_modules),
                Some(&self.module_files),
            );
        });
        self.has_data_analysis = true;
    }

    /// The diagnostics of a build: those of the check, the promises about costs that do
    /// not hold in this build, and `E5039` when an executable has no `main` to start
    /// with. The one of an imported module is a function like the others.
    pub fn build_diagnostics(&self, build: &cost::Settings) -> Vec<Diagnostic> {
        let mut diagnostics = self.diagnostics.clone();
        if has_errors(&diagnostics) {
            return diagnostics;
        }
        diagnostics.extend(self.broken_cost_contracts(build));
        diagnostics.extend(self.broken_panic_setting(build.artifact));
        if build.artifact != ArtifactKind::Exe {
            return diagnostics;
        }
        if self.resolution.entry_main().is_none() {
            let mut missing = [Diagnostic::error(
                "E5039",
                "the program has no `main` function in its entry file",
                &self.file,
                crate::span::Span::new(0, 0),
            )
            .with_help(
                "add `fn main() -> Int { 0 }`, build a library with `liyana build --artifact lib`, \
                 or run the tests of the file with `liyana test`",
            )];
            attach_line_columns(&mut missing);
            diagnostics.extend(missing);
        }
        diagnostics
    }

    /// The errors of attributes such as `#[no_alloc]` that a build has and the check does
    /// not have: the check judges an executable for this computer.
    pub fn broken_cost_contracts(&self, build: &cost::Settings) -> Vec<Diagnostic> {
        if build.artifact == ArtifactKind::Exe && !build.is_wasm {
            return Vec::new();
        }
        let mut found = cost::contracts::check(self, build, &ON_DISK);
        found.retain(Diagnostic::is_error);
        attach_line_columns(&mut found);
        sort_diagnostics(&mut found);
        found
    }

    /// Adds the errors and warnings of `[checks] panic = ".."` in `liyana.toml` (see
    /// [`panic_setting`]). A command that checks or builds a program calls this. One that
    /// only reads a program does not: its answer helps to repair such an error.
    pub fn check_panic_setting(&mut self, sources: &Sources) {
        if has_errors(&self.diagnostics) {
            return;
        }
        let started = Instant::now();
        let found = self.panic_diagnostics(sources);
        if !found.is_empty() {
            self.diagnostics.extend(found);
            sort_diagnostics(&mut self.diagnostics);
        }
        self.timings.verify_ms += elapsed_ms(started);
    }

    /// Diagnostics for the editor without modifying the program used by name lookup.
    pub(crate) fn panic_diagnostics(&self, sources: &Sources) -> Vec<Diagnostic> {
        let mut found = panic_setting::check(self, sources, Product::Program);
        if !found.is_empty() {
            let spans = found.iter_mut().flat_map(|it| &mut it.spans);
            attach_positions(spans, sources);
        }
        found
    }

    /// The errors of `[checks] panic = "deny"` that an object file or a library has and the
    /// check does not have: other code can call it.
    pub fn broken_panic_setting(&self, artifact: ArtifactKind) -> Vec<Diagnostic> {
        if artifact == ArtifactKind::Exe {
            return Vec::new();
        }
        let mut found = panic_setting::check(self, &ON_DISK, Product::Library);
        found.retain(Diagnostic::is_error);
        attach_line_columns(&mut found);
        sort_diagnostics(&mut found);
        found
    }

    /// The program for the code generator: contracts are assertions, and the
    /// functions have their calling convention. The program must have no
    /// errors.
    pub fn lowered(&self) -> ir::Program {
        self.lowered_for(ArtifactKind::Exe, &LinkOptions::default())
    }

    /// Like `lowered`. C code can call the `pub` functions of the entry package, and
    /// hands its arguments over: all of them in an object file or a library, and those
    /// that the C code in `link` names in an executable.
    pub fn lowered_for(&self, artifact: ArtifactKind, link: &LinkOptions) -> ir::Program {
        self.lowered_for_build(artifact, link, None)
    }

    fn lowered_for_build(
        &self,
        artifact: ArtifactKind,
        link: &LinkOptions,
        verified: Option<&VerifiedClauses>,
    ) -> ir::Program {
        // Only a program that runs can check the proofs.
        let is_program = artifact == ArtifactKind::Exe;
        let proofs = is_program.then(|| CheckedProofs::from_env(self)).flatten();
        let checks = proofs.map_or(Checks::WithoutProved(verified), Checks::Marked);
        self.lowered_with(artifact, link, BTreeSet::new(), checks)
    }

    /// The functions that C code can call.
    pub(crate) fn exported(
        &self,
        artifact: ArtifactKind,
        link: &LinkOptions,
    ) -> BTreeSet<ir::SymbolId> {
        let c_code = (artifact == ArtifactKind::Exe).then(|| CCode::of(link));
        let mut exported = BTreeSet::new();
        for (index, _) in self.package_items() {
            match &self.ir.items[index] {
                ir::Item::Function(func)
                    if func.visibility == ast::Visibility::Public
                        && !func.is_extern
                        && !func.is_intrinsic
                        && func.generics.is_empty()
                        && c_code.as_ref().is_none_or(|code| code.calls(&func.name)) =>
                {
                    exported.insert(func.symbol);
                }
                _ => {}
            }
        }
        exported
    }

    /// Like `lowered_with_code`, for the analysis of `#[no_panic]`: each check is there, and
    /// says whether `proofs` has it.
    pub(crate) fn lowered_with_proofs(
        &self,
        artifact: ArtifactKind,
        link: &LinkOptions,
        with_code: BTreeSet<ir::SymbolId>,
        proofs: CheckedProofs,
    ) -> ir::Program {
        self.lowered_with(artifact, link, with_code, Checks::Marked(proofs))
    }

    /// Like `lowered_for`. The functions in `with_code` get code also when nothing calls
    /// them.
    pub fn lowered_with_code(
        &self,
        artifact: ArtifactKind,
        link: &LinkOptions,
        with_code: BTreeSet<ir::SymbolId>,
    ) -> ir::Program {
        self.lowered_with(artifact, link, with_code, Checks::WithoutProved(None))
    }

    /// Like `lowered_with_code`, for an analysis that asks nothing about checks. The code has
    /// the overflow checks that a build leaves out: to find them takes longer than all other
    /// work here, and a check asks for no memory and calls no function that returns.
    pub(crate) fn lowered_for_analysis(
        &self,
        artifact: ArtifactKind,
        link: &LinkOptions,
        with_code: BTreeSet<ir::SymbolId>,
    ) -> ir::Program {
        self.lowered_with(artifact, link, with_code, Checks::All)
    }

    /// The two analyses of an ownership report have different roots.
    /// Borrow their shared indexes only until both solves have finished.
    pub(crate) fn lowered_for_report(
        &mut self,
        artifact: ArtifactKind,
        link: &LinkOptions,
    ) -> (
        Vec<ownership::ShareEntry>,
        BTreeMap<ir::SymbolId, Vec<ownership::ParameterMode>>,
        ir::Program,
    ) {
        let _lower = telemetry::work::phase("lowering");
        let with_code = self.package_functions();
        let exported = self.exported(artifact, link);
        let mut lowered = telemetry::timed("lowering", "contracts", || {
            lower_with_proofs(&self.ir, None)
        });
        let roots = self.sort_roots(&mut lowered, &with_code);
        let needs_data = !self.has_data_analysis;
        let (shares, modes, plan) = self.with_report_inputs(|inputs| {
            telemetry::timed("lowering", "call_plan", || {
                inputs.call_plan(&exported, &roots)
            })
        });
        // The lowering above cloned the IR before a first report populated its data.
        if needs_data {
            lowered.ownership.data.clone_from(&self.ir.ownership.data);
        }
        (
            shares,
            modes,
            self.apply_plan(lowered, exported, with_code, false, plan),
        )
    }

    /// Only in the executable IR. Keep the source call for queries, diagnostics and
    /// contract checking. The helper takes the same two arguments, in the same order.
    /// Include it as a root of the ownership solve, including for cost reports.
    fn sort_roots<'a>(
        &self,
        lowered: &mut ir::Program,
        with_code: &'a BTreeSet<ir::SymbolId>,
    ) -> Cow<'a, BTreeSet<ir::SymbolId>> {
        let mut roots = Cow::Borrowed(with_code);
        let mut sort = None;
        let mut ascending = None;
        if !self.module_files.contains_key("std.vec")
            || self.diagnostics.iter().any(|d| d.code == "E2127")
        {
            return roots;
        }
        for (item, module) in self.ir.items.iter().zip(&self.item_modules) {
            let ir::Item::Function(f) = item else {
                continue;
            };
            if !module.as_ref().is_some_and(|m| m == &["std", "vec"]) {
                continue;
            }
            match f.name.as_str() {
                "sort" => sort = Some(f.symbol),
                "sort_ascending_int" => ascending = Some(f.symbol),
                _ => {}
            }
        }
        let (Some(sort), Some(ascending)) = (sort, ascending) else {
            return roots;
        };
        let eligible = |args: &ir::CallTypeArgs| args.callee == sort && args.types == ["Int"];
        if !self.ir.call_type_args.values().any(eligible) {
            return roots;
        }
        let mut replaced = Vec::new();
        ir::visit_exprs_mut(lowered, &mut |expr| {
            let ir::ExprKind::Call {
                callee,
                args,
                symbol: Some(target),
                type_args,
                ..
            } = &mut expr.kind
            else {
                return;
            };
            if *target != sort || !self.ir.call_type_args.get(&expr.node).is_some_and(eligible) {
                return;
            }
            let [_, less] = args.as_slice() else { return };
            let ir::ExprKind::Closure { params, body, .. } = &less.kind else {
                return;
            };
            let [left, right] = params.as_slice() else {
                return;
            };
            let Some(ir::ExprKind::Binary {
                op: ast::BinOp::Lt,
                lhs,
                rhs,
            }) = body.tail.as_ref().map(|e| &e.kind)
            else {
                return;
            };
            if !body.stmts.is_empty()
                || left.name == right.name
                || !matches!(&lhs.kind, ir::ExprKind::Var(n) if n == &left.name)
                || !matches!(&rhs.kind, ir::ExprKind::Var(n) if n == &right.name)
            {
                return;
            }
            *target = ascending;
            callee.kind = ir::ExprKind::Var("sort_ascending_int".into());
            type_args.clear();
            replaced.push(expr.node);
        });
        if !replaced.is_empty() {
            roots.to_mut().insert(ascending);
            for node in replaced {
                lowered.call_type_args.remove(&node);
            }
        }
        roots
    }

    fn lowered_with(
        &self,
        artifact: ArtifactKind,
        link: &LinkOptions,
        with_code: BTreeSet<ir::SymbolId>,
        checks: Checks<'_>,
    ) -> ir::Program {
        let _lower = telemetry::work::phase("lowering");
        let exported = self.exported(artifact, link);
        let leaves_out = matches!(checks, Checks::WithoutProved(_));
        let mut lowered = telemetry::timed("lowering", "contracts", || match checks {
            Checks::WithoutProved(Some(verified)) => contracts::lower_verified(&self.ir, verified),
            Checks::Marked(proofs) => lower_with_proofs(&self.ir, Some(proofs)),
            Checks::WithoutProved(None) | Checks::All => lower_with_proofs(&self.ir, None),
        });
        let roots = self.sort_roots(&mut lowered, &with_code);
        let plan = telemetry::timed("lowering", "call_plan", || {
            ownership::call_plan(&self.ir, &self.typecheck, &exported, &roots)
        });
        self.apply_plan(lowered, exported, with_code, leaves_out, plan)
    }

    fn apply_plan(
        &self,
        mut lowered: ir::Program,
        exported: BTreeSet<ir::SymbolId>,
        with_code: BTreeSet<ir::SymbolId>,
        leaves_out: bool,
        (calls, borrows, reached): ownership::CallPlan,
    ) -> ir::Program {
        lowered.ownership.calls = calls;
        lowered.ownership.borrows = borrows;
        if leaves_out {
            lowered.proved_steps = telemetry::timed("lowering", "proved_steps", || {
                ProvedSteps::of(&self.ir, &reached)
            });
        }
        lowered.ownership.exported = exported;
        lowered.ownership.with_code = with_code;
        lowered
    }
}

/// The checks at run time that the lowered program has.
enum Checks<'a> {
    /// Those of a build, which leaves out the overflow checks of proved steps.
    WithoutProved(Option<&'a VerifiedClauses>),
    All,
    /// All of them, and each one says whether the proofs have it.
    Marked(CheckedProofs),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FrontendTimings {
    pub load_ms: f64,
    pub ir_build_ms: f64,
    pub effect_normalize_ms: f64,
    pub resolve_ms: f64,
    pub typecheck_ms: f64,
    pub verify_ms: f64,
}

impl FrontendTimings {
    pub fn total_ms(self) -> f64 {
        self.load_ms
            + self.ir_build_ms
            + self.effect_normalize_ms
            + self.resolve_ms
            + self.typecheck_ms
            + self.verify_ms
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildArtifact {
    Exe,
    Obj,
    Lib,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FrontendOptions {
    pub offline: bool,
}

/// Stack size for threads that run the compiler. The front end and the code generator call
/// themselves for each level of a program. A build without optimization needs up to 190 KiB
/// for a level, and a program has at most [`crate::parser::MOST_LEVELS`]. The system gives a
/// thread the memory only for the part of its stack that it uses.
pub const COMPILER_THREAD_STACK_BYTES: usize = 512 * 1024 * 1024;

/// Runs `work` on a new thread named `name` with [`COMPILER_THREAD_STACK_BYTES`] of stack and
/// returns its result. A panic in `work` is resumed on the calling thread. Returns an error only
/// when the thread cannot be created.
pub fn run_on_compiler_stack<F, R>(name: &str, work: F) -> std::io::Result<R>
where
    F: FnOnce() -> R + Send,
    R: Send,
{
    #[cfg(test)]
    let work = crate::port_corpus::in_new_thread(work);
    std::thread::scope(|scope| {
        let handle = std::thread::Builder::new()
            .name(name.to_string())
            .stack_size(COMPILER_THREAD_STACK_BYTES)
            .spawn_scoped(scope, work)?;
        match handle.join() {
            Ok(result) => Ok(result),
            Err(payload) => std::panic::resume_unwind(payload),
        }
    })
}

pub fn run_frontend(path: &Path) -> anyhow::Result<FrontendOutput> {
    run_frontend_with_options(path, FrontendOptions::default())
}

pub fn run_frontend_with_options(
    path: &Path,
    options: FrontendOptions,
) -> anyhow::Result<FrontendOutput> {
    run_frontend_with_sources(path, options, &ON_DISK)
}

/// A CLI check reports only the load diagnostics when a file does not parse.
/// Editors and the CLI display of inferred holes still need the partial check.
pub fn run_frontend_for_diagnostics(
    path: &Path,
    options: FrontendOptions,
) -> anyhow::Result<FrontendOutput> {
    LoadRequest::single(&ON_DISK).frontend_for_diagnostics(path, options)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Recovery {
    Full,
    Diagnostics,
}

/// Like [`run_frontend_with_options`], for a report about the costs of the program
/// ([`cost::report`]). The check of a promise such as `#[no_alloc]` needs the costs of all
/// functions too. This keeps them, so that the report does not have to find them again.
/// `sources` is that of [`run_frontend_with_sources`].
pub fn run_frontend_for_costs(
    path: &Path,
    options: FrontendOptions,
    sources: &Sources,
) -> anyhow::Result<FrontendOutput> {
    LoadRequest::single(sources).frontend_for_costs(path, options)
}

impl LoadRequest<'_> {
    /// Check one entry against the package request's immutable sources.
    pub fn frontend(
        &mut self,
        path: &Path,
        options: FrontendOptions,
    ) -> anyhow::Result<FrontendOutput> {
        run_frontend_and_keep_costs(
            path,
            options,
            self,
            Tests::Checked,
            Recovery::Full,
            |_| (),
            None,
        )
    }

    /// Plain CLI diagnostics may discard type checking after a syntax error.
    pub fn frontend_for_diagnostics(
        &mut self,
        path: &Path,
        options: FrontendOptions,
    ) -> anyhow::Result<FrontendOutput> {
        run_frontend_and_keep_costs(
            path,
            options,
            self,
            Tests::Checked,
            Recovery::Diagnostics,
            |_| (),
            None,
        )
    }

    /// Check an entry and retain only this entry's costs in its output.
    pub fn frontend_for_costs(
        &mut self,
        path: &Path,
        options: FrontendOptions,
    ) -> anyhow::Result<FrontendOutput> {
        let mut costs = None;
        let keep = |found| costs = Some(found);
        let mut front = run_frontend_and_keep_costs(
            path,
            options,
            self,
            Tests::Checked,
            Recovery::Full,
            keep,
            None,
        )?;
        front.known_costs = costs;
        Ok(front)
    }
}

/// Like [`run_frontend_with_options`], with the text of `sources` for the files
/// that have one there.
pub fn run_frontend_with_sources(
    path: &Path,
    options: FrontendOptions,
    sources: &Sources,
) -> anyhow::Result<FrontendOutput> {
    run_frontend_with_tests(path, options, sources, Tests::Checked)
}

/// Like [`run_frontend_with_options`], for a program that is compiled: it has no test
/// functions (see [`program_tests`]).
pub fn run_frontend_without_tests(
    path: &Path,
    options: FrontendOptions,
) -> anyhow::Result<FrontendOutput> {
    run_build_passes(path, options, None)
}

/// One build owns both the checked program and its clause verdicts. The program
/// remains available for diagnostics, but cannot be edited between verification
/// and lowering. A mutable [`FrontendOutput`] never carries these facts.
pub struct BuildFrontend<'a> {
    front: FrontendOutput,
    settings: cost::Settings<'a>,
    verified: Option<VerifiedClauses>,
}

impl BuildFrontend<'_> {
    pub fn frontend(&self) -> &FrontendOutput {
        &self.front
    }

    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        self.front.build_diagnostics(&self.settings)
    }

    /// Lower the checked program for this build only. Call this after an
    /// error-free [`Self::diagnostics`].
    pub fn lowered(&self) -> ir::Program {
        self.front.lowered_for_build(
            self.settings.artifact,
            self.settings.link,
            self.verified.as_ref(),
        )
    }
}

/// Like [`run_frontend_without_tests`], but for a single build with fixed
/// settings. Only an ordinary executable for this host can reuse the proofs
/// of the frontend. Explicit targets and foreign callers take the general path.
pub fn run_frontend_for_build<'a>(
    path: &Path,
    options: FrontendOptions,
    settings: cost::Settings<'a>,
    target: Option<&str>,
) -> anyhow::Result<BuildFrontend<'a>> {
    let native = target.is_none()
        && !settings.is_wasm
        && settings.artifact == ArtifactKind::Exe
        && *settings.link == LinkOptions::default()
        && !CheckedProofs::requested();
    let mut verified = native.then(VerifiedClauses::default);
    let front = run_build_passes(path, options, verified.as_mut())?;
    if has_errors(&front.diagnostics) {
        verified = None;
    }
    Ok(BuildFrontend {
        front,
        settings,
        verified,
    })
}

fn run_build_passes(
    path: &Path,
    options: FrontendOptions,
    verified: Option<&mut VerifiedClauses>,
) -> anyhow::Result<FrontendOutput> {
    let mut front = run_frontend_and_keep_costs(
        path,
        options,
        &mut LoadRequest::single(&ON_DISK),
        Tests::LeftOut,
        Recovery::Full,
        |_| (),
        verified,
    )?;
    front.check_panic_setting(&ON_DISK);
    Ok(front)
}

/// Runs the frontend for `text` in the place of the text of `file`, which does not have to
/// exist: its folder says what the text can import.
pub(crate) fn run_frontend_on_text(
    file: &Path,
    text: &str,
    options: FrontendOptions,
    tests: Tests,
) -> anyhow::Result<FrontendOutput> {
    let file = machine_paths::canonical_machine_path_buf(file);
    let sources = Sources::from([(file.clone(), text.to_string())]);
    run_frontend_with_tests(&file, options, &sources, tests)
}

/// The test functions that stay in the program.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tests {
    Checked,
    /// Only those of the entry module are checked.
    OfEntry,
    LeftOut,
}

fn run_frontend_with_tests(
    path: &Path,
    options: FrontendOptions,
    sources: &Sources,
    tests: Tests,
) -> anyhow::Result<FrontendOutput> {
    run_frontend_and_keep_costs(
        path,
        options,
        &mut LoadRequest::single(sources),
        tests,
        Recovery::Full,
        |_| (),
        None,
    )
}

/// `keep` gets the costs of the program when a promise needs them.
fn run_frontend_and_keep_costs(
    path: &Path,
    options: FrontendOptions,
    request: &mut LoadRequest<'_>,
    tests: Tests,
    recovery: Recovery,
    keep: impl FnOnce(cost::KnownCosts),
    verified: Option<&mut VerifiedClauses>,
) -> anyhow::Result<FrontendOutput> {
    let sources = request.sources;
    let mut front = run_frontend_passes(path, options, request, tests, recovery, verified)?;
    if !has_errors(&front.diagnostics) {
        let started = Instant::now();
        let _unstable = telemetry::work::phase("unstable");
        front = unstable::check(front, sources);
        sort_diagnostics(&mut front.diagnostics);
        front.timings.typecheck_ms += elapsed_ms(started);
    }
    if !has_errors(&front.diagnostics) && cost::contracts::is_used(&front.ir) {
        let _costs = telemetry::work::phase("cost_checks");
        let started = Instant::now();
        let link = resolve_native_link_options(&find_project_root(path))?;
        let build = cost::Settings::of_program(&link);
        let (mut found, costs) = cost::contracts::check_and_keep(&front, &build, sources);
        if let Some(costs) = costs {
            keep(cost::KnownCosts::new(&build, sources, costs));
        }
        // Without its tests, a program can have no code for a function that only they use.
        found.retain(|found| tests == Tests::Checked || found.is_error());
        front.diagnostics.extend(found);
        sort_diagnostics(&mut front.diagnostics);
        front.timings.verify_ms += elapsed_ms(started);
    }
    let spans = front.diagnostics.iter_mut().flat_map(|it| &mut it.spans);
    attach_positions(spans, sources);
    Ok(front)
}

/// What the loader and the resolver know about a program, for `liyana names`.
pub struct NamedProgram {
    /// Nothing when the compiler read no program.
    pub(crate) names: Option<(ir::Program, Resolution)>,
    pub(crate) module_order: Vec<Vec<String>>,
    pub(crate) item_modules: Vec<Option<Vec<String>>>,
    /// Without the errors about types.
    pub(crate) diagnostics: Vec<Diagnostic>,
}

impl NamedProgram {
    pub fn read(path: &Path, options: FrontendOptions) -> anyhow::Result<Self> {
        let file = machine_paths::canonical_machine_path(&entry_of(path)?);
        let load = LoadOptions {
            offline: options.offline,
        };
        let mut load = LoadRequest::single(&ON_DISK).load_entry(path, load)?;
        let mut diagnostics = std::mem::take(&mut load.diagnostics);
        let loaded = diagnostics.len();
        let load_failed = has_errors(&diagnostics);
        let named = load.program.take().map(|mut ast| {
            resolve_names(
                &mut ast,
                &load,
                &file,
                Tests::Checked,
                &ON_DISK,
                &mut diagnostics,
                &mut FrontendTimings::default(),
            )
        });
        if load_failed {
            // Like `liyana check`: the others are mostly results of the first ones.
            diagnostics.truncate(loaded);
        }
        let mut item_modules = Vec::new();
        let names = named.map(|named| {
            diagnostics.retain(|it| !named.type_errors.contains(it));
            item_modules = named.item_modules;
            (named.ir, named.resolution)
        });
        sort_diagnostics(&mut diagnostics);
        let spans = diagnostics.iter_mut().flat_map(|it| &mut it.spans);
        attach_positions(spans, &ON_DISK);
        Ok(Self {
            names,
            module_order: load.module_order,
            item_modules,
            diagnostics,
        })
    }
}

/// The file where the program at `path` starts.
fn entry_of(path: &Path) -> anyhow::Result<PathBuf> {
    match package_loader::resolve_entry_path(path, &ON_DISK) {
        // The load reports the error of the manifest.
        Err(err) if err.is::<DiagnosticError>() => Ok(ProjectFile::Manifest.path_in(path)),
        entry => entry,
    }
}

/// A program after the resolver, before the type checker changes it.
struct Named {
    ir: ir::Program,
    resolution: Resolution,
    item_modules: Vec<Option<Vec<String>>>,
    has_tests: bool,
    traits_of_paths: associated_types::TraitsOfPaths,
    /// The errors about associated types. `diagnostics` has them too.
    type_errors: Vec<Diagnostic>,
}

/// Builds the IR of a loaded program and resolves its names.
fn resolve_names(
    ast: &mut ast::Program,
    load: &PackageLoadResult,
    file: &str,
    tests: Tests,
    sources: &Sources,
    diagnostics: &mut Vec<Diagnostic>,
    timings: &mut FrontendTimings,
) -> Named {
    let mut item_modules = load.item_modules.clone();
    let entry = ast.module.as_ref().map(|module| module.path.clone());
    let kept = (tests == Tests::OfEntry).then_some(&entry);
    let had_tests = tests != Tests::Checked
        && program_tests::leave_out(ast, &mut item_modules, &load.module_imports, kept);

    let ir_phase = telemetry::work::phase("ir");
    let ir_build_started = Instant::now();
    let modules = type_names::Modules {
        of_items: &item_modules,
        imports: &load.module_imports,
        packages: &load.module_packages,
        files: &load.module_files,
        entry_file: file,
    };
    let mut separated = type_names::separate(ast, &modules, sources);
    diagnostics.extend(separated.diagnostics);
    let program = separated.program.as_mut().unwrap_or(ast);
    let (originals, type_errors) = associated_types::resolve(program, &modules, sources);
    diagnostics.extend(type_errors.iter().cloned());
    let written_items = program.items.len();
    let mut additions = Additions::find(program, &item_modules, &load.module_imports);
    additions.add_to(program, &mut item_modules);
    let mut ir = ir_builder::build_loaded(program, &item_modules, &load.module_imports);
    additions.complete(&mut ir);
    let has_tests = had_tests || additions.has_tests();
    ir_builder::add_modules_of_default_functions(program, &mut item_modules);
    program.items.truncate(written_items);
    let traits_of_paths = originals.restore(program);
    timings.ir_build_ms = elapsed_ms(ir_build_started);
    drop(ir_phase);
    let effects_phase = telemetry::work::phase("effects");
    let normalize_started = Instant::now();
    crate::effects::normalize(&mut ir);
    timings.effect_normalize_ms = elapsed_ms(normalize_started);
    drop(effects_phase);

    let resolve_phase = telemetry::work::phase("resolve");
    let resolve_started = Instant::now();
    let (resolution, resolve_diags) = resolver::resolve_with_package_context(
        &ir,
        file,
        Some(&item_modules),
        Some(&load.module_imports),
        Some(&load.module_files),
        Some(&load.module_packages),
    );
    timings.resolve_ms = elapsed_ms(resolve_started);
    drop(resolve_phase);
    diagnostics.extend(resolve_diags);
    Named {
        ir,
        resolution,
        item_modules,
        has_tests,
        traits_of_paths,
        type_errors,
    }
}

fn run_frontend_passes(
    path: &Path,
    options: FrontendOptions,
    request: &mut LoadRequest<'_>,
    tests: Tests,
    recovery: Recovery,
    verified: Option<&mut VerifiedClauses>,
) -> anyhow::Result<FrontendOutput> {
    let sources = request.sources;
    let file = machine_paths::canonical_machine_path(&entry_of(path)?);
    let mut timings = FrontendTimings::default();
    let load_phase = telemetry::work::phase("load");
    let load_started = Instant::now();
    let mut load = request.load_entry(
        path,
        LoadOptions {
            offline: options.offline,
        },
    )?;
    timings.load_ms = elapsed_ms(load_started);
    drop(load_phase);
    let mut diagnostics = Vec::new();
    diagnostics.append(&mut load.diagnostics);
    // Lexer, parser and package errors leave a partial program. Semantic
    // errors on it are mostly cascades of the syntax error (an `E1202` for a
    // body cut short, an `E1208` for `format` in `format!(..)`), so only the
    // loading diagnostics are reported until the source parses.
    let load_diagnostic_count = diagnostics.len();
    let load_failed = has_errors(&diagnostics);

    let mut ast = if let Some(ast) = load.program.take() {
        ast
    } else {
        return Ok(FrontendOutput {
            ast: ast::Program {
                module: None,
                imports: Vec::new(),
                items: Vec::new(),
                span: crate::span::Span::new(0, 0),
            },
            ir: ir::Program {
                schema_version: ir::CURRENT_IR_SCHEMA_VERSION,
                module: None,
                imports: Vec::new(),
                items: Vec::new(),
                symbols: Vec::new(),
                types: Vec::new(),
                generic_instantiations: Vec::new(),
                expr_type_hints: Default::default(),
                integer_types: Default::default(),
                types_with_effects: Default::default(),
                call_type_args: Default::default(),
                value_symbols: Default::default(),
                constant_values: Default::default(),
                allowed_values: Default::default(),
                allowed_at: Default::default(),
                ownership: Default::default(),
                core_impls: Default::default(),
                trait_method_impls: Default::default(),
                dyn_supertraits: Default::default(),
                measured_calls: Default::default(),
                checked_proofs: None,
                proved_steps: Default::default(),
                projections: Default::default(),
                trait_contracts: Default::default(),
                inherited_contracts: Default::default(),
                dyn_calls: Default::default(),
                span: crate::span::Span::new(0, 0),
            },
            resolution: Resolution {
                functions: Default::default(),
                module_function_infos: Default::default(),
                module_struct_infos: Default::default(),
                module_enum_infos: Default::default(),
                structs: Default::default(),
                enums: Default::default(),
                traits: Default::default(),
                trait_impls: Default::default(),
                imports: Default::default(),
                module_imports: Default::default(),
                entry_module: None,
                function_modules: Default::default(),
                struct_modules: Default::default(),
                enum_modules: Default::default(),
                module_functions: Default::default(),
                module_exported_functions: Default::default(),
                module_exported_structs: Default::default(),
                module_exported_enums: Default::default(),
                visible_functions: Default::default(),
                import_aliases: Default::default(),
                ambiguous_import_aliases: Default::default(),
                module_import_aliases: Default::default(),
                module_ambiguous_import_aliases: Default::default(),
                module_packages: Default::default(),
                module_files: Default::default(),
            },
            typecheck: TypecheckOutput::default(),
            diagnostics,
            item_modules: Vec::new(),
            has_tests: false,
            module_files: load.module_files,
            traits_of_paths: Default::default(),
            file,
            timings,
            known_costs: None,
            has_data_analysis: false,
        });
    };
    let Named {
        mut ir,
        resolution,
        item_modules,
        has_tests,
        traits_of_paths,
        type_errors,
    } = resolve_names(
        &mut ast,
        &load,
        &file,
        tests,
        sources,
        &mut diagnostics,
        &mut timings,
    );

    // A stopped check reports E1381 even after a load error. Do not discard
    // that check, or a partial check requested by a client such as the editor.
    let diagnostics_only = load_failed && recovery == Recovery::Diagnostics;
    let discard = diagnostics_only && !typecheck::may_exceed_type_limit(&ir);
    let typecheck_phase = (!discard).then(|| telemetry::work::phase("typecheck"));
    let typecheck_started = Instant::now();
    let mut typecheck = if discard {
        TypecheckOutput::default()
    } else {
        typecheck::check_with_context(
            &ir,
            &resolution,
            &file,
            Some(&item_modules),
            Some(&load.module_files),
            sources,
        )
    };
    if diagnostics_only || typecheck.is_stopped {
        if !discard {
            timings.typecheck_ms = elapsed_ms(typecheck_started);
        }
        if typecheck.is_stopped {
            diagnostics.append(&mut typecheck.diagnostics);
        } else {
            // Even if we needed the type limit check, none of the ownership
            // or verification results on this partial file would be reported.
            diagnostics.truncate(load_diagnostic_count);
        }
        sort_diagnostics(&mut diagnostics);
        return Ok(FrontendOutput {
            ast,
            ir,
            resolution,
            typecheck,
            diagnostics,
            item_modules,
            has_tests,
            module_files: load.module_files,
            traits_of_paths,
            file,
            timings,
            known_costs: None,
            has_data_analysis: false,
        });
    }
    let around = typecheck::drop_effects::Surroundings {
        resolution: &resolution,
        file: &file,
        item_modules: Some(&item_modules),
        module_files: Some(&load.module_files),
        sources,
    };
    let has_drops = ownership::has_drop_with_effects(&ir);
    let can_have_changes = typecheck::change_effect::can_have_changes(&ir);
    let unapplied = (has_drops || can_have_changes).then(|| ir.clone());
    apply_typecheck_output(&mut ir, &typecheck);
    if let Some(unapplied) = unapplied.as_ref().filter(|_| can_have_changes) {
        typecheck::change_effect::add_change_effects(&mut typecheck, unapplied, &mut ir, around);
    }
    timings.typecheck_ms = elapsed_ms(typecheck_started);
    drop(typecheck_phase);
    let contracts_phase = telemetry::work::phase("contract_checks");
    contracts::operations::drop_proved(&ir, &typecheck.open_checks, &mut typecheck.diagnostics);
    associated_types::drop_hole_diagnostics(&type_errors, &mut typecheck.diagnostics);
    let has_errors_so_far = has_errors(&diagnostics) || has_errors(&typecheck.diagnostics);
    if !has_errors_so_far {
        contracts::inherit(
            &mut ir,
            &mut typecheck,
            &file,
            &item_modules,
            &load.module_files,
        );
    }
    drop(contracts_phase);
    let ownership_phase = telemetry::work::phase("ownership");
    let mut ownership_diagnostics = ownership::check(
        &mut ir,
        &typecheck,
        &file,
        Some(&item_modules),
        Some(&load.module_files),
        sources,
    );
    if let Some(unapplied) = unapplied.filter(|_| has_drops) {
        let more = typecheck::drop_effects::add_drop_effects(
            &mut typecheck,
            &unapplied,
            &ir,
            around,
            &ownership_diagnostics,
        );
        associated_types::drop_hole_diagnostics(&type_errors, &mut typecheck.diagnostics);
        ownership_diagnostics.extend(more);
    }
    diagnostics.extend(typecheck.diagnostics.iter().cloned());
    diagnostics.extend(ownership_diagnostics);

    // The analysis of data relies on a program without errors.
    if !has_errors(&diagnostics) {
        diagnostics.extend(ownership::check_captured_references(
            &ir,
            &typecheck,
            &file,
            Some(&item_modules),
            Some(&load.module_files),
        ));
        diagnostics.extend(ownership::check_drop_circles(
            &ir,
            &typecheck,
            &file,
            Some(&item_modules),
            Some(&load.module_files),
        ));
        diagnostics.extend(ownership::check_no_share(
            &mut ir,
            &typecheck,
            &file,
            Some(&item_modules),
            Some(&load.module_files),
        ));
    }

    let is_accepted = !has_errors(&diagnostics);
    drop(ownership_phase);
    let verify_phase = telemetry::work::phase("verify");
    let verify_started = Instant::now();
    diagnostics.extend(contracts::verify_for_build(
        &ir,
        &file,
        Some(&item_modules),
        Some(&load.module_files),
        verified.filter(|_| is_accepted),
    ));
    if is_accepted {
        diagnostics.extend(contracts::check_calls(
            &ir,
            &file,
            Some(&item_modules),
            Some(&load.module_files),
        ));
        diagnostics.extend(contracts::check_measures(
            &ir,
            &file,
            Some(&item_modules),
            Some(&load.module_files),
        ));
        diagnostics.extend(contracts::check_tests(
            &ir,
            &typecheck,
            &file,
            Some(&item_modules),
            Some(&load.module_files),
        ));
        diagnostics.extend(contracts::check_contracts_of_traits(
            &ir,
            &typecheck,
            &file,
            Some(&item_modules),
            Some(&load.module_files),
        ));
    }
    timings.verify_ms = elapsed_ms(verify_started);
    drop(verify_phase);

    if load_failed {
        diagnostics.truncate(load_diagnostic_count);
    }
    sort_diagnostics(&mut diagnostics);

    let attrs = BTreeMap::from([
        ("input".to_string(), json!(file)),
        ("offline".to_string(), json!(options.offline)),
    ]);
    telemetry::emit_phase(
        "frontend",
        "load",
        "ok",
        std::time::Duration::from_secs_f64(timings.load_ms / 1000.0),
        attrs.clone(),
    );
    telemetry::emit_phase(
        "frontend",
        "ir_build",
        "ok",
        std::time::Duration::from_secs_f64(timings.ir_build_ms / 1000.0),
        attrs.clone(),
    );
    telemetry::emit_phase(
        "frontend",
        "resolve",
        "ok",
        std::time::Duration::from_secs_f64(timings.resolve_ms / 1000.0),
        attrs.clone(),
    );
    telemetry::emit_phase(
        "frontend",
        "typecheck",
        if has_errors(&diagnostics) {
            "error"
        } else {
            "ok"
        },
        std::time::Duration::from_secs_f64(timings.typecheck_ms / 1000.0),
        attrs.clone(),
    );
    telemetry::emit_phase(
        "frontend",
        "verify",
        "ok",
        std::time::Duration::from_secs_f64(timings.verify_ms / 1000.0),
        attrs.clone(),
    );
    telemetry::emit_metric(
        "frontend",
        "diagnostic_count",
        diagnostics.len() as f64,
        attrs,
    );

    Ok(FrontendOutput {
        ast,
        ir,
        resolution,
        typecheck,
        diagnostics,
        item_modules,
        has_tests,
        module_files: load.module_files,
        traits_of_paths,
        file,
        timings,
        known_costs: None,
        has_data_analysis: false,
    })
}

pub fn has_errors(diags: &[Diagnostic]) -> bool {
    diags.iter().any(|d| matches!(d.severity, Severity::Error))
}

/// Writes into the program what the type checker resolved: inferred types,
/// rewritten expressions, call targets and argument orders.
pub(crate) fn apply_typecheck_output(ir: &mut ir::Program, checked: &TypecheckOutput) {
    ir.generic_instantiations = checked.generic_instantiations.clone();
    apply_typed_hole_types(ir, &checked.hole_types);
    // A rewrite brings the code inside of it as the program has it.
    let element_places = element_places(ir, checked);
    apply_expr_rewrites(ir, &checked.expr_rewrites, &element_places);
    apply_reference_assignments(ir, &checked.reference_assignments);
    apply_dereferences(ir, &checked.dereferences);
    apply_refinement_reads(ir, &checked.refinement_reads);
    for item in &mut ir.items {
        if let ir::Item::Struct(strukt) = item {
            let fields = strukt
                .fields
                .iter()
                .map(|f| f.name.clone())
                .collect::<Vec<_>>();
            if let Some(invariant) = strukt.invariant.as_mut() {
                ir::resolve_invariant_self(invariant, strukt.shape, &fields);
            }
        }
    }
    apply_closure_signatures(ir, &checked.closure_signatures);
    apply_variant_callees(ir, &checked.variant_callees);
    apply_struct_variants(ir, &checked.variant_struct_inits, &checked.pattern_rewrites);
    apply_let_binding_types(
        ir,
        &checked.let_binding_types,
        &checked.let_types_from_later_use,
    );
    ir.expr_type_hints = checked.expr_type_hints.clone();
    ir.integer_types = checked.integer_types();
    ir.call_type_args = checked.call_type_args.clone();
    ir.core_impls = checked.core_impls.clone();
    ir.value_symbols = checked.value_symbols.clone();
    ir.dyn_calls = checked.dyn_calls.clone();
    ir.constant_values = checked.constant_values.clone();
    ir.allowed_values = checked.allowed_values.clone();
    ir.allowed_at = checked.allowed_at.clone();
    ir.trait_method_impls = checked.trait_method_impls.clone();
    ir.dyn_supertraits = checked.dyn_supertraits.clone();
    ir.projections = checked.projections.clone();
    apply_call_arg_orders(ir, &checked.call_arg_orders);
    apply_call_symbols(ir, &checked.call_symbols);
    apply_call_target_modules(ir, &checked.call_target_modules);
    for ty in &mut ir.types {
        if let Cow::Owned(erased) = crate::fn_effects::erase(&ty.repr) {
            let written = std::mem::replace(&mut ty.repr, erased);
            ir.types_with_effects.insert(ty.id, written);
        }
    }
}

fn apply_call_arg_orders(program: &mut ir::Program, orders: &BTreeMap<ir::NodeId, Vec<usize>>) {
    for item in &mut program.items {
        match item {
            ir::Item::Function(func) => {
                if let Some(req) = func.requires.as_mut() {
                    reorder_call_args_in_expr(req, orders);
                }
                if let Some(ens) = func.ensures.as_mut() {
                    reorder_call_args_in_expr(ens, orders);
                }
                reorder_call_args_in_block(&mut func.body, orders);
            }
            ir::Item::Struct(strukt) => {
                for field in &mut strukt.fields {
                    if let Some(default) = field.default_value.as_mut() {
                        reorder_call_args_in_expr(default, orders);
                    }
                }
                if let Some(invariant) = strukt.invariant.as_mut() {
                    reorder_call_args_in_expr(invariant, orders);
                }
            }
            ir::Item::Enum(_) | ir::Item::Effect(_) => {}
            ir::Item::Trait(trait_def) => {
                for method in &mut trait_def.methods {
                    if let Some(req) = method.requires.as_mut() {
                        reorder_call_args_in_expr(req, orders);
                    }
                    if let Some(ens) = method.ensures.as_mut() {
                        reorder_call_args_in_expr(ens, orders);
                    }
                    reorder_call_args_in_block(&mut method.body, orders);
                }
            }
            ir::Item::Impl(impl_def) => {
                for method in &mut impl_def.methods {
                    if let Some(req) = method.requires.as_mut() {
                        reorder_call_args_in_expr(req, orders);
                    }
                    if let Some(ens) = method.ensures.as_mut() {
                        reorder_call_args_in_expr(ens, orders);
                    }
                    reorder_call_args_in_block(&mut method.body, orders);
                }
            }
        }
    }
}

fn reorder_call_args_in_block(block: &mut ir::Block, orders: &BTreeMap<ir::NodeId, Vec<usize>>) {
    for stmt in &mut block.stmts {
        match stmt {
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Assign { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => reorder_call_args_in_expr(expr, orders),
            ir::Stmt::Return {
                expr: Some(expr), ..
            } => reorder_call_args_in_expr(expr, orders),
            ir::Stmt::Return { expr: None, .. } => {}
        }
    }
    if let Some(tail) = &mut block.tail {
        reorder_call_args_in_expr(tail, orders);
    }
}

fn reorder_call_args_in_expr(expr: &mut ir::Expr, orders: &BTreeMap<ir::NodeId, Vec<usize>>) {
    match &mut expr.kind {
        ir::ExprKind::Call {
            callee,
            args,
            arg_names,
            ..
        } => {
            reorder_call_args_in_expr(callee, orders);
            for arg in args.iter_mut() {
                reorder_call_args_in_expr(arg, orders);
            }

            if let Some(order) = orders.get(&expr.node) {
                if order.len() == args.len() {
                    let valid = order.iter().all(|idx| *idx < args.len()) && {
                        let mut seen = std::collections::BTreeSet::new();
                        order.iter().all(|idx| seen.insert(*idx))
                    };
                    if valid {
                        let new_args = order
                            .iter()
                            .map(|idx| args[*idx].clone())
                            .collect::<Vec<_>>();
                        *args = new_args;
                        if !arg_names.is_empty() {
                            let mut reordered_names = order
                                .iter()
                                .map(|idx| arg_names.get(*idx).cloned().unwrap_or(None))
                                .collect::<Vec<_>>();
                            if reordered_names.iter().all(|name| name.is_none()) {
                                reordered_names.clear();
                            }
                            *arg_names = reordered_names;
                        }
                    }
                }
            }
        }
        ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args.iter_mut() {
                reorder_call_args_in_expr(arg, orders);
            }
        }
        ir::ExprKind::Closure { body, .. } => reorder_call_args_in_block(body, orders),
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            reorder_call_args_in_expr(cond, orders);
            reorder_call_args_in_block(then_block, orders);
            reorder_call_args_in_block(else_block, orders);
        }
        ir::ExprKind::While { cond, body, .. } => {
            reorder_call_args_in_expr(cond, orders);
            reorder_call_args_in_block(body, orders);
        }
        ir::ExprKind::Loop { body, .. } => reorder_call_args_in_block(body, orders),
        ir::ExprKind::Break {
            expr: Some(inner), ..
        }
        | ir::ExprKind::Return { expr: Some(inner) } => reorder_call_args_in_expr(inner, orders),
        ir::ExprKind::Break { expr: None, .. }
        | ir::ExprKind::Return { expr: None }
        | ir::ExprKind::Continue { .. } => {}
        ir::ExprKind::Match {
            expr: scrutinee,
            arms,
        } => {
            reorder_call_args_in_expr(scrutinee, orders);
            for arm in arms {
                if let Some(guard) = arm.guard.as_mut() {
                    reorder_call_args_in_expr(guard, orders);
                }
                reorder_call_args_in_expr(&mut arm.body, orders);
            }
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            reorder_call_args_in_expr(lhs, orders);
            reorder_call_args_in_expr(rhs, orders);
        }
        ir::ExprKind::Unary { expr: inner, .. }
        | ir::ExprKind::Borrow { expr: inner, .. }
        | ir::ExprKind::Await { expr: inner }
        | ir::ExprKind::Try { expr: inner } => reorder_call_args_in_expr(inner, orders),
        ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
            reorder_call_args_in_block(block, orders)
        }
        ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                reorder_call_args_in_expr(value, orders);
            }
        }
        ir::ExprKind::FieldAccess { base, .. } => reorder_call_args_in_expr(base, orders),
        ir::ExprKind::Int(..)
        | ir::ExprKind::Float(..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_) => {}
    }
}

fn intern_type_id(program: &mut ir::Program, repr: &str) -> ir::TypeId {
    if let Some(existing) = program.types.iter().find(|ty| ty.repr == repr) {
        return existing.id;
    }
    let next_id = program
        .types
        .iter()
        .map(|ty| ty.id.0)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let id = ir::TypeId(next_id);
    program.types.push(ir::TypeDef {
        id,
        repr: repr.to_string(),
    });
    id
}

/// Writes the parameter and return types the checker found for closures
/// that omit them (`|x| x + 1`), so code generation sees every closure
/// fully typed.
fn apply_closure_signatures(
    program: &mut ir::Program,
    signatures: &BTreeMap<ir::NodeId, typecheck::ClosureSignature>,
) {
    if signatures.is_empty() {
        return;
    }
    let concrete = |repr: &str| !repr.contains("<?>");
    let mut ids: BTreeMap<ir::NodeId, (Vec<Option<ir::TypeId>>, Option<ir::TypeId>)> =
        BTreeMap::new();
    for (node, signature) in signatures {
        let params = signature
            .params
            .iter()
            .map(|repr| concrete(repr).then(|| intern_type_id(program, repr)))
            .collect();
        let ret = concrete(&signature.ret).then(|| intern_type_id(program, &signature.ret));
        ids.insert(*node, (params, ret));
    }
    let holes = program
        .types
        .iter()
        .filter(|ty| ty.repr == "<?>")
        .map(|ty| ty.id)
        .collect::<BTreeSet<_>>();
    ir::visit_exprs_mut(program, &mut |expr| {
        let Some((param_ids, ret_id)) = ids.get(&expr.node) else {
            return;
        };
        if let ir::ExprKind::Closure {
            params, ret_type, ..
        } = &mut expr.kind
        {
            for (param, id) in params.iter_mut().zip(param_ids) {
                if param.ty.is_none() {
                    param.ty = *id;
                }
            }
            if holes.contains(ret_type) {
                if let Some(id) = ret_id {
                    *ret_type = *id;
                }
            }
        }
    });
}

/// Writes the types the checker inferred for `_` holes in function
/// signatures and struct fields into the IR, so code generation and later
/// passes see concrete types.
fn apply_typed_hole_types(program: &mut ir::Program, holes: &typecheck::TypedHoleTypes) {
    if holes.fn_params.is_empty() && holes.fn_returns.is_empty() && holes.struct_fields.is_empty() {
        return;
    }
    let param_ids = holes
        .fn_params
        .iter()
        .map(|(key, repr)| (*key, intern_type_id(program, repr)))
        .collect::<BTreeMap<_, _>>();
    let return_ids = holes
        .fn_returns
        .iter()
        .map(|(symbol, repr)| (*symbol, intern_type_id(program, repr)))
        .collect::<BTreeMap<_, _>>();
    let field_ids = holes
        .struct_fields
        .iter()
        .map(|(key, repr)| (key.clone(), intern_type_id(program, repr)))
        .collect::<BTreeMap<_, _>>();
    let apply_fn = |func: &mut ir::Function| {
        for (idx, param) in func.params.iter_mut().enumerate() {
            if let Some(type_id) = param_ids.get(&(func.symbol, idx)) {
                param.ty = *type_id;
            }
        }
        if let Some(type_id) = return_ids.get(&func.symbol) {
            func.ret_type = *type_id;
        }
    };
    for item in &mut program.items {
        match item {
            ir::Item::Function(func) => apply_fn(func),
            ir::Item::Struct(strukt) => {
                for field in &mut strukt.fields {
                    if let Some(type_id) = field_ids.get(&(strukt.name.clone(), field.name.clone()))
                    {
                        field.ty = *type_id;
                    }
                }
            }
            ir::Item::Enum(_) | ir::Item::Effect(_) => {}
            ir::Item::Trait(trait_def) => trait_def.methods.iter_mut().for_each(apply_fn),
            ir::Item::Impl(impl_def) => impl_def.methods.iter_mut().for_each(apply_fn),
        }
    }
}

/// Let binding types to write into the IR: untyped lets in async functions
/// (whose frames need concrete local types), lets annotated with a `_`
/// hole, and untyped lets whose type only a later use fixed (#513), in any
/// function.
struct LetTypeFill<'a> {
    types: BTreeMap<ir::SymbolId, ir::TypeId>,
    hole_type_ids: BTreeSet<ir::TypeId>,
    from_later_use: &'a BTreeSet<ir::SymbolId>,
    fill_untyped: bool,
}

fn apply_let_binding_types(
    program: &mut ir::Program,
    let_binding_types: &BTreeMap<ir::SymbolId, String>,
    from_later_use: &BTreeSet<ir::SymbolId>,
) {
    let types = let_binding_types
        .iter()
        .map(|(symbol, repr)| (*symbol, intern_type_id(program, repr)))
        .collect::<BTreeMap<_, _>>();
    let hole_type_ids = program
        .types
        .iter()
        .filter(|ty| ty.repr.contains("<?>"))
        .map(|ty| ty.id)
        .collect::<BTreeSet<_>>();
    let async_fill = LetTypeFill {
        types: types.clone(),
        hole_type_ids: hole_type_ids.clone(),
        from_later_use,
        fill_untyped: true,
    };
    let sync_fill = LetTypeFill {
        types,
        hole_type_ids,
        from_later_use,
        fill_untyped: false,
    };
    let in_function = |func: &mut ir::Function| {
        let fill = if func.is_async {
            &async_fill
        } else {
            &sync_fill
        };
        for clause in func.requires.iter_mut().chain(&mut func.ensures) {
            apply_let_binding_types_in_expr(clause, fill);
        }
        apply_let_binding_types_in_block(&mut func.body, fill);
    };
    for item in &mut program.items {
        match item {
            ir::Item::Function(func) => in_function(func),
            ir::Item::Struct(def) => {
                if let Some(invariant) = &mut def.invariant {
                    apply_let_binding_types_in_expr(invariant, &sync_fill);
                }
            }
            ir::Item::Enum(_) | ir::Item::Effect(_) => {}
            ir::Item::Trait(def) => def.methods.iter_mut().for_each(in_function),
            ir::Item::Impl(def) => def.methods.iter_mut().for_each(in_function),
        }
    }
}

fn apply_let_binding_types_in_block(block: &mut ir::Block, let_binding_types: &LetTypeFill<'_>) {
    for stmt in &mut block.stmts {
        match stmt {
            ir::Stmt::Let {
                symbol, ty, expr, ..
            } => {
                let replace = match ty {
                    None => {
                        let_binding_types.fill_untyped
                            || let_binding_types.from_later_use.contains(symbol)
                    }
                    Some(declared) => let_binding_types.hole_type_ids.contains(declared),
                };
                if replace {
                    if let Some(type_id) = let_binding_types.types.get(symbol) {
                        *ty = Some(*type_id);
                    }
                }
                apply_let_binding_types_in_expr(expr, let_binding_types);
            }
            ir::Stmt::Assign { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => {
                apply_let_binding_types_in_expr(expr, let_binding_types);
            }
            ir::Stmt::Return {
                expr: Some(expr), ..
            } => apply_let_binding_types_in_expr(expr, let_binding_types),
            ir::Stmt::Return { expr: None, .. } => {}
        }
    }
    if let Some(tail) = &mut block.tail {
        apply_let_binding_types_in_expr(tail, let_binding_types);
    }
}

fn apply_let_binding_types_in_expr(expr: &mut ir::Expr, let_binding_types: &LetTypeFill<'_>) {
    match &mut expr.kind {
        ir::ExprKind::Call { callee, args, .. } => {
            apply_let_binding_types_in_expr(callee, let_binding_types);
            for arg in args {
                apply_let_binding_types_in_expr(arg, let_binding_types);
            }
        }
        ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args {
                apply_let_binding_types_in_expr(arg, let_binding_types);
            }
        }
        ir::ExprKind::Closure { body, .. } => {
            apply_let_binding_types_in_block(body, let_binding_types);
        }
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            apply_let_binding_types_in_expr(cond, let_binding_types);
            apply_let_binding_types_in_block(then_block, let_binding_types);
            apply_let_binding_types_in_block(else_block, let_binding_types);
        }
        ir::ExprKind::While { cond, body, .. } => {
            apply_let_binding_types_in_expr(cond, let_binding_types);
            apply_let_binding_types_in_block(body, let_binding_types);
        }
        ir::ExprKind::Loop { body, .. }
        | ir::ExprKind::UnsafeBlock { block: body }
        | ir::ExprKind::Block { block: body } => {
            apply_let_binding_types_in_block(body, let_binding_types);
        }
        ir::ExprKind::Break {
            expr: Some(inner), ..
        }
        | ir::ExprKind::Return { expr: Some(inner) } => {
            apply_let_binding_types_in_expr(inner, let_binding_types);
        }
        ir::ExprKind::Break { expr: None, .. }
        | ir::ExprKind::Return { expr: None }
        | ir::ExprKind::Continue { .. } => {}
        ir::ExprKind::Match {
            expr: scrutinee,
            arms,
        } => {
            apply_let_binding_types_in_expr(scrutinee, let_binding_types);
            for arm in arms {
                if let Some(guard) = arm.guard.as_mut() {
                    apply_let_binding_types_in_expr(guard, let_binding_types);
                }
                apply_let_binding_types_in_expr(&mut arm.body, let_binding_types);
            }
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            apply_let_binding_types_in_expr(lhs, let_binding_types);
            apply_let_binding_types_in_expr(rhs, let_binding_types);
        }
        ir::ExprKind::Unary { expr: inner, .. }
        | ir::ExprKind::Borrow { expr: inner, .. }
        | ir::ExprKind::Await { expr: inner }
        | ir::ExprKind::Try { expr: inner } => {
            apply_let_binding_types_in_expr(inner, let_binding_types);
        }
        ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                apply_let_binding_types_in_expr(value, let_binding_types);
            }
        }
        ir::ExprKind::FieldAccess { base, .. } => {
            apply_let_binding_types_in_expr(base, let_binding_types);
        }
        ir::ExprKind::Int(..)
        | ir::ExprKind::Float(..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_) => {}
    }
}

fn apply_call_target_modules(
    program: &mut ir::Program,
    modules: &BTreeMap<ir::NodeId, Vec<String>>,
) {
    for item in &mut program.items {
        match item {
            ir::Item::Function(func) => {
                if let Some(req) = func.requires.as_mut() {
                    qualify_call_targets_in_expr(req, modules);
                }
                if let Some(ens) = func.ensures.as_mut() {
                    qualify_call_targets_in_expr(ens, modules);
                }
                qualify_call_targets_in_block(&mut func.body, modules);
            }
            ir::Item::Struct(strukt) => {
                for field in &mut strukt.fields {
                    if let Some(default) = field.default_value.as_mut() {
                        qualify_call_targets_in_expr(default, modules);
                    }
                }
                if let Some(invariant) = strukt.invariant.as_mut() {
                    qualify_call_targets_in_expr(invariant, modules);
                }
            }
            ir::Item::Enum(_) | ir::Item::Effect(_) => {}
            ir::Item::Trait(trait_def) => {
                for method in &mut trait_def.methods {
                    if let Some(req) = method.requires.as_mut() {
                        qualify_call_targets_in_expr(req, modules);
                    }
                    if let Some(ens) = method.ensures.as_mut() {
                        qualify_call_targets_in_expr(ens, modules);
                    }
                    qualify_call_targets_in_block(&mut method.body, modules);
                }
            }
            ir::Item::Impl(impl_def) => {
                for method in &mut impl_def.methods {
                    if let Some(req) = method.requires.as_mut() {
                        qualify_call_targets_in_expr(req, modules);
                    }
                    if let Some(ens) = method.ensures.as_mut() {
                        qualify_call_targets_in_expr(ens, modules);
                    }
                    qualify_call_targets_in_block(&mut method.body, modules);
                }
            }
        }
    }
}

/// The index expressions `v[i]` that stand for the element in its place, not
/// for its value: the program borrows the element or a part of it, or calls a
/// `&mut self` method on it. They keep their form, see `ir::element_access`.
fn element_places(program: &mut ir::Program, checked: &TypecheckOutput) -> BTreeSet<ir::NodeId> {
    let mut places = BTreeSet::new();
    if checked.vec_elements.is_empty() {
        return places;
    }
    // The references whose value is used at once: `*(&place)` is that value.
    let mut read = checked
        .dereferences
        .keys()
        .copied()
        .collect::<BTreeSet<_>>();
    ir::visit_exprs_mut(program, &mut |expr| {
        let mut place = match &expr.kind {
            ir::ExprKind::FieldAccess { base, field } if crate::ast::is_dereference(field) => {
                read.insert(base.node);
                return;
            }
            ir::ExprKind::Borrow { expr: place, .. } if !read.contains(&expr.node) => place,
            ir::ExprKind::Call { callee, args, .. } => {
                let call = checked.mutable_receiver_calls.get(&expr.node);
                match call.and_then(|call| call.receiver(callee, args)) {
                    Some(place) => place,
                    None => return,
                }
            }
            _ => return,
        };
        let mut elements = Vec::new();
        loop {
            place = match &place.kind {
                ir::ExprKind::Var(_) => break,
                ir::ExprKind::FieldAccess { base, .. } => base,
                ir::ExprKind::Borrow { expr, .. } => expr,
                _ => match ir::element_access(place) {
                    Some((vec, _)) if checked.vec_elements.contains(&place.node) => {
                        elements.push(place.node);
                        vec
                    }
                    // The element of a temporary value.
                    _ => return,
                },
            };
        }
        places.extend(elements);
    });
    places
}

/// Substitutes the expressions the checker type-checked in an equivalent
/// std form (`v[i]`, `[a, b]`, `v.len()`); see
/// `TypecheckOutput::expr_rewrites`. The expressions in `kept` stay as they are.
fn apply_expr_rewrites(
    program: &mut ir::Program,
    rewrites: &BTreeMap<ir::NodeId, ir::Expr>,
    kept: &BTreeSet<ir::NodeId>,
) {
    let mut pending = rewrites.clone();
    pending.retain(|node, _| !kept.contains(node));
    if pending.is_empty() {
        return;
    }
    ir::visit_exprs_mut(program, &mut |expr| {
        // A replacement keeps the original node, so each one applies once;
        // nested rewrites inside it are found as the walk descends.
        if let Some(replacement) = pending.remove(&expr.node) {
            *expr = replacement;
        }
    });
}

/// Marks where an assignment goes through a reference: `r.x = v` writes the
/// field `x` of the value behind `r`. `values` has the nodes of the assigned
/// values.
fn apply_reference_assignments(program: &mut ir::Program, values: &BTreeSet<ir::NodeId>) {
    if values.is_empty() {
        return;
    }
    ir::visit_blocks_mut(program, &mut |block| {
        for stmt in &mut block.stmts {
            let ir::Stmt::Assign {
                path, expr, span, ..
            } = stmt
            else {
                continue;
            };
            if !values.contains(&expr.node) {
                continue;
            }
            let through = ir::PlaceProjection::Field {
                name: crate::ast::REFERENCE_FIELD.to_string(),
                span: *span,
            };
            match path.first_mut() {
                Some(first @ ir::PlaceProjection::Field { .. }) if is_dereference(first) => {
                    *first = through;
                }
                _ => path.insert(0, through),
            }
        }
    });
}

fn is_dereference(step: &ir::PlaceProjection) -> bool {
    matches!(step, ir::PlaceProjection::Field { name, .. } if name == crate::ast::DEREF_FIELD)
}

/// Puts a dereference around each expression that is used through a reference;
/// see `TypecheckOutput::dereferences`. `*(&place)` is `place` itself.
fn apply_dereferences(program: &mut ir::Program, dereferences: &BTreeMap<ir::NodeId, ir::NodeId>) {
    // The reference in the dereference that was written last: the walk visits
    // it next.
    let mut inside = None;
    ir::visit_exprs_mut(program, &mut |expr| {
        let written = inside.take() == Some(expr.node);
        if let Some(node) = dereferences.get(&expr.node).filter(|_| !written) {
            inside = Some(expr.node);
            let reference = ir::Expr {
                node: expr.node,
                kind: std::mem::replace(&mut expr.kind, ir::ExprKind::Unit),
                span: expr.span,
            };
            expr.node = *node;
            expr.kind = ir::ExprKind::FieldAccess {
                base: Box::new(reference),
                field: crate::ast::REFERENCE_FIELD.to_string(),
            };
        }
        while let Some(place) = borrowed_place(expr) {
            *expr = place;
            inside = None;
        }
    });
}

/// Writes `port.0` where the program uses the value inside of a refinement type,
/// see `TypecheckOutput::refinement_reads`.
fn apply_refinement_reads(program: &mut ir::Program, reads: &BTreeMap<ir::NodeId, ir::NodeId>) {
    if reads.is_empty() {
        return;
    }
    // The value in the access that was written last: the walk visits it next.
    let mut inside = None;
    ir::visit_exprs_mut(program, &mut |expr| {
        let written = inside.take() == Some(expr.node);
        let Some(node) = reads.get(&expr.node).filter(|_| !written) else {
            return;
        };
        inside = Some(expr.node);
        let value = ir::Expr {
            node: expr.node,
            kind: std::mem::replace(&mut expr.kind, ir::ExprKind::Unit),
            span: expr.span,
        };
        expr.node = *node;
        expr.kind = ir::ExprKind::FieldAccess {
            base: Box::new(value),
            field: "0".to_string(),
        };
    });
}

/// `place` when `expr` is `*(&place)`.
fn borrowed_place(expr: &mut ir::Expr) -> Option<ir::Expr> {
    let ir::ExprKind::FieldAccess { base, field } = &mut expr.kind else {
        return None;
    };
    let ir::ExprKind::Borrow { expr: place, .. } = &mut base.kind else {
        return None;
    };
    if field != crate::ast::REFERENCE_FIELD {
        return None;
    }
    let unit = ir::Expr {
        node: place.node,
        kind: ir::ExprKind::Unit,
        span: place.span,
    };
    Some(std::mem::replace(&mut **place, unit))
}

/// Canonicalizes variant expressions the checker resolved: a unit variant
/// value (`Red`, `Color::Red`, `None`) becomes a constructor call without
/// arguments, and `Option::Some(x)`-style calls use the builtin name.
fn apply_variant_callees(program: &mut ir::Program, callees: &BTreeMap<ir::NodeId, String>) {
    if callees.is_empty() {
        return;
    }
    let mut pending = callees.clone();
    ir::visit_exprs_mut(program, &mut |expr| {
        // Each node is rewritten once; the new callee keeps the node id.
        let Some(callee_name) = pending.remove(&expr.node) else {
            return;
        };
        match &mut expr.kind {
            ir::ExprKind::Var(_) => {
                expr.kind = ir::ExprKind::Call {
                    is_path: false,
                    callee: Box::new(ir::Expr {
                        node: expr.node,
                        kind: ir::ExprKind::Var(callee_name),
                        span: expr.span,
                    }),
                    args: Vec::new(),
                    arg_names: Vec::new(),
                    type_args: Vec::new(),
                    symbol: None,
                };
            }
            ir::ExprKind::Call { callee, .. } => {
                if let ir::ExprKind::Var(name) = &mut callee.kind {
                    *name = callee_name;
                }
            }
            _ => {}
        }
    });
}

/// Rewrites struct-like variant constructions into constructor calls with a
/// payload struct literal, and struct-like variant patterns into variant
/// patterns with a payload struct pattern (see `TypecheckOutput`).
fn apply_struct_variants(
    program: &mut ir::Program,
    inits: &BTreeMap<ir::NodeId, typecheck::VariantStructInit>,
    patterns: &BTreeMap<ir::NodeId, ir::Pattern>,
) {
    if inits.is_empty() && patterns.is_empty() {
        return;
    }
    fn rewrite_pattern(pattern: &mut ir::Pattern, patterns: &BTreeMap<ir::NodeId, ir::Pattern>) {
        if let Some(rewritten) = patterns.get(&pattern.node) {
            *pattern = rewritten.clone();
        }
        match &mut pattern.kind {
            ir::PatternKind::Or { patterns: parts }
            | ir::PatternKind::Variant { args: parts, .. } => {
                for part in parts {
                    rewrite_pattern(part, patterns);
                }
            }
            ir::PatternKind::Struct { fields, .. } => {
                for field in fields {
                    rewrite_pattern(&mut field.pattern, patterns);
                }
            }
            ir::PatternKind::Binding { pattern, .. } => rewrite_pattern(pattern, patterns),
            _ => {}
        }
    }
    ir::visit_exprs_mut(program, &mut |expr| {
        if let Some(init) = inits.get(&expr.node) {
            if let ir::ExprKind::StructInit { fields, .. } = &mut expr.kind {
                let fields = std::mem::take(fields);
                expr.kind = ir::ExprKind::Call {
                    is_path: false,
                    callee: Box::new(ir::Expr {
                        node: expr.node,
                        kind: ir::ExprKind::Var(init.callee.clone()),
                        span: expr.span,
                    }),
                    args: vec![ir::Expr {
                        node: init.payload_node,
                        kind: ir::ExprKind::StructInit {
                            name: init.payload_struct.clone(),
                            fields,
                        },
                        span: expr.span,
                    }],
                    arg_names: Vec::new(),
                    type_args: Vec::new(),
                    symbol: None,
                };
            }
        }
        if let ir::ExprKind::Match { arms, .. } = &mut expr.kind {
            for arm in arms {
                rewrite_pattern(&mut arm.pattern, patterns);
            }
        }
    });
}

fn apply_call_symbols(program: &mut ir::Program, symbols: &BTreeMap<ir::NodeId, ir::SymbolId>) {
    for item in &mut program.items {
        match item {
            ir::Item::Function(func) => {
                if let Some(req) = func.requires.as_mut() {
                    attach_call_symbols_in_expr(req, symbols);
                }
                if let Some(ens) = func.ensures.as_mut() {
                    attach_call_symbols_in_expr(ens, symbols);
                }
                attach_call_symbols_in_block(&mut func.body, symbols);
            }
            ir::Item::Struct(strukt) => {
                for field in &mut strukt.fields {
                    if let Some(default) = field.default_value.as_mut() {
                        attach_call_symbols_in_expr(default, symbols);
                    }
                }
                if let Some(invariant) = strukt.invariant.as_mut() {
                    attach_call_symbols_in_expr(invariant, symbols);
                }
            }
            ir::Item::Enum(_) | ir::Item::Effect(_) => {}
            ir::Item::Trait(trait_def) => {
                for method in &mut trait_def.methods {
                    if let Some(req) = method.requires.as_mut() {
                        attach_call_symbols_in_expr(req, symbols);
                    }
                    if let Some(ens) = method.ensures.as_mut() {
                        attach_call_symbols_in_expr(ens, symbols);
                    }
                    attach_call_symbols_in_block(&mut method.body, symbols);
                }
            }
            ir::Item::Impl(impl_def) => {
                for method in &mut impl_def.methods {
                    if let Some(req) = method.requires.as_mut() {
                        attach_call_symbols_in_expr(req, symbols);
                    }
                    if let Some(ens) = method.ensures.as_mut() {
                        attach_call_symbols_in_expr(ens, symbols);
                    }
                    attach_call_symbols_in_block(&mut method.body, symbols);
                }
            }
        }
    }
}

fn qualify_call_targets_in_block(
    block: &mut ir::Block,
    modules: &BTreeMap<ir::NodeId, Vec<String>>,
) {
    for stmt in &mut block.stmts {
        match stmt {
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Assign { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => qualify_call_targets_in_expr(expr, modules),
            ir::Stmt::Return {
                expr: Some(expr), ..
            } => qualify_call_targets_in_expr(expr, modules),
            ir::Stmt::Return { expr: None, .. } => {}
        }
    }
    if let Some(tail) = &mut block.tail {
        qualify_call_targets_in_expr(tail, modules);
    }
}

fn attach_call_symbols_in_block(
    block: &mut ir::Block,
    symbols: &BTreeMap<ir::NodeId, ir::SymbolId>,
) {
    for stmt in &mut block.stmts {
        match stmt {
            ir::Stmt::Let { expr, .. }
            | ir::Stmt::Assign { expr, .. }
            | ir::Stmt::Expr { expr, .. }
            | ir::Stmt::Assert { expr, .. } => attach_call_symbols_in_expr(expr, symbols),
            ir::Stmt::Return {
                expr: Some(expr), ..
            } => attach_call_symbols_in_expr(expr, symbols),
            ir::Stmt::Return { expr: None, .. } => {}
        }
    }
    if let Some(tail) = &mut block.tail {
        attach_call_symbols_in_expr(tail, symbols);
    }
}

fn attach_call_symbols_in_expr(expr: &mut ir::Expr, symbols: &BTreeMap<ir::NodeId, ir::SymbolId>) {
    match &mut expr.kind {
        ir::ExprKind::Call {
            callee,
            args,
            symbol,
            ..
        } => {
            attach_call_symbols_in_expr(callee, symbols);
            for arg in args.iter_mut() {
                attach_call_symbols_in_expr(arg, symbols);
            }
            *symbol = symbols.get(&expr.node).copied();
        }
        ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args.iter_mut() {
                attach_call_symbols_in_expr(arg, symbols);
            }
        }
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            attach_call_symbols_in_expr(cond, symbols);
            attach_call_symbols_in_block(then_block, symbols);
            attach_call_symbols_in_block(else_block, symbols);
        }
        ir::ExprKind::While { cond, body, .. } => {
            attach_call_symbols_in_expr(cond, symbols);
            attach_call_symbols_in_block(body, symbols);
        }
        ir::ExprKind::Loop { body, .. }
        | ir::ExprKind::UnsafeBlock { block: body }
        | ir::ExprKind::Block { block: body } => {
            attach_call_symbols_in_block(body, symbols);
        }
        ir::ExprKind::Break {
            expr: Some(inner), ..
        }
        | ir::ExprKind::Return { expr: Some(inner) } => attach_call_symbols_in_expr(inner, symbols),
        ir::ExprKind::Break { expr: None, .. }
        | ir::ExprKind::Return { expr: None }
        | ir::ExprKind::Continue { .. } => {}
        ir::ExprKind::Match { expr: inner, arms } => {
            attach_call_symbols_in_expr(inner, symbols);
            for arm in arms {
                if let Some(guard) = arm.guard.as_mut() {
                    attach_call_symbols_in_expr(guard, symbols);
                }
                attach_call_symbols_in_expr(&mut arm.body, symbols);
            }
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            attach_call_symbols_in_expr(lhs, symbols);
            attach_call_symbols_in_expr(rhs, symbols);
        }
        ir::ExprKind::Unary { expr: inner, .. }
        | ir::ExprKind::Borrow { expr: inner, .. }
        | ir::ExprKind::Await { expr: inner }
        | ir::ExprKind::Try { expr: inner } => attach_call_symbols_in_expr(inner, symbols),
        ir::ExprKind::FieldAccess { base, .. } => attach_call_symbols_in_expr(base, symbols),
        ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields.iter_mut() {
                attach_call_symbols_in_expr(value, symbols);
            }
        }
        ir::ExprKind::Closure { body, .. } => attach_call_symbols_in_block(body, symbols),
        ir::ExprKind::Int(..)
        | ir::ExprKind::Float(..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_) => {}
    }
}

fn qualify_call_targets_in_expr(expr: &mut ir::Expr, modules: &BTreeMap<ir::NodeId, Vec<String>>) {
    match &mut expr.kind {
        ir::ExprKind::Call { callee, args, .. } => {
            qualify_call_targets_in_expr(callee, modules);
            for arg in args.iter_mut() {
                qualify_call_targets_in_expr(arg, modules);
            }

            let Some(module_path) = modules.get(&expr.node) else {
                return;
            };
            let ir::ExprKind::Var(name) = &callee.kind else {
                return;
            };
            let path = module_path
                .iter()
                .cloned()
                .chain(std::iter::once(name.clone()))
                .collect::<Vec<_>>();
            **callee = build_qualified_callee_expr(&path, callee.span);
        }
        ir::ExprKind::TemplateLiteral { args, .. } => {
            for arg in args.iter_mut() {
                qualify_call_targets_in_expr(arg, modules);
            }
        }
        ir::ExprKind::Closure { body, .. } => qualify_call_targets_in_block(body, modules),
        ir::ExprKind::If {
            cond,
            then_block,
            else_block,
        } => {
            qualify_call_targets_in_expr(cond, modules);
            qualify_call_targets_in_block(then_block, modules);
            qualify_call_targets_in_block(else_block, modules);
        }
        ir::ExprKind::While { cond, body, .. } => {
            qualify_call_targets_in_expr(cond, modules);
            qualify_call_targets_in_block(body, modules);
        }
        ir::ExprKind::Loop { body, .. } => qualify_call_targets_in_block(body, modules),
        ir::ExprKind::Break {
            expr: Some(inner), ..
        }
        | ir::ExprKind::Return { expr: Some(inner) } => {
            qualify_call_targets_in_expr(inner, modules)
        }
        ir::ExprKind::Break { expr: None, .. }
        | ir::ExprKind::Return { expr: None }
        | ir::ExprKind::Continue { .. } => {}
        ir::ExprKind::Match {
            expr: scrutinee,
            arms,
        } => {
            qualify_call_targets_in_expr(scrutinee, modules);
            for arm in arms {
                if let Some(guard) = arm.guard.as_mut() {
                    qualify_call_targets_in_expr(guard, modules);
                }
                qualify_call_targets_in_expr(&mut arm.body, modules);
            }
        }
        ir::ExprKind::Binary { lhs, rhs, .. } => {
            qualify_call_targets_in_expr(lhs, modules);
            qualify_call_targets_in_expr(rhs, modules);
        }
        ir::ExprKind::Unary { expr: inner, .. }
        | ir::ExprKind::Borrow { expr: inner, .. }
        | ir::ExprKind::Await { expr: inner }
        | ir::ExprKind::Try { expr: inner } => qualify_call_targets_in_expr(inner, modules),
        ir::ExprKind::UnsafeBlock { block } | ir::ExprKind::Block { block } => {
            qualify_call_targets_in_block(block, modules)
        }
        ir::ExprKind::StructInit { fields, .. } => {
            for (_, value, _) in fields {
                qualify_call_targets_in_expr(value, modules);
            }
        }
        ir::ExprKind::FieldAccess { base, .. } => qualify_call_targets_in_expr(base, modules),
        ir::ExprKind::Int(..)
        | ir::ExprKind::Float(..)
        | ir::ExprKind::Bool(_)
        | ir::ExprKind::Char(_)
        | ir::ExprKind::String(_)
        | ir::ExprKind::Unit
        | ir::ExprKind::Var(_) => {}
    }
}

fn build_qualified_callee_expr(path: &[String], span: crate::span::Span) -> ir::Expr {
    let mut segments = path.iter();
    let head = segments
        .next()
        .cloned()
        .unwrap_or_else(|| "<missing>".to_string());
    let mut expr = ir::Expr {
        node: ir::NodeId(0),
        kind: ir::ExprKind::Var(head),
        span,
    };
    for segment in segments {
        expr = ir::Expr {
            node: ir::NodeId(0),
            kind: ir::ExprKind::FieldAccess {
                base: Box::new(expr),
                field: segment.clone(),
            },
            span,
        };
    }
    expr
}

/// The diagnostics without repetitions, in the order of the files. When there are more than
/// `max_errors`, the most useful ones stay: errors before warnings and notes, and an error
/// at its place before the errors of the functions that call it.
pub fn sort_and_cap_diagnostics(
    mut diagnostics: Vec<Diagnostic>,
    max_errors: usize,
) -> CappedDiagnostics {
    sort_diagnostics(&mut diagnostics);
    diagnostics.dedup();
    let total = diagnostics.len();
    let mut order = (0..total).collect::<Vec<_>>();
    order.sort_by_key(|index| {
        let diagnostic = &diagnostics[*index];
        let is_of_a_caller = matches!(diagnostic.code.as_str(), "E2005" | "E2009");
        (severity_rank(&diagnostic.severity), is_of_a_caller)
    });
    let left_out = order.into_iter().skip(max_errors).collect::<BTreeSet<_>>();
    let shown = diagnostics.into_iter().enumerate();
    let shown = shown.filter(|(index, _)| !left_out.contains(index));
    CappedDiagnostics {
        shown: shown.map(|(_, diagnostic)| diagnostic).collect(),
        total,
    }
}

pub struct CappedDiagnostics {
    pub shown: Vec<Diagnostic>,
    /// How many there are, also those that are not in `shown`.
    pub total: usize,
}

pub fn sort_diagnostics(diagnostics: &mut [Diagnostic]) {
    diagnostics.sort_by_cached_key(diagnostic_sort_key);
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DiagnosticSortKey {
    has_no_span: bool,
    first_span_file: PathBuf,
    first_span_start: usize,
    first_span_end: usize,
    severity_rank: u8,
    code: String,
    message: String,
    spans: Vec<(String, usize, usize, Option<String>)>,
    help: Vec<String>,
    fixes: Vec<DiagnosticFixKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DiagnosticFixKey {
    message: String,
    replacement: Option<String>,
    start: Option<usize>,
    end: Option<usize>,
}

fn diagnostic_sort_key(diag: &Diagnostic) -> DiagnosticSortKey {
    let first_span = diag.spans.first();
    DiagnosticSortKey {
        has_no_span: first_span.is_none(),
        // One file can have a relative path in one message and an absolute one in another.
        first_span_file: first_span
            .and_then(|span| std::path::absolute(&span.file).ok())
            .unwrap_or_default(),
        first_span_start: first_span.map_or(0, |span| span.start),
        first_span_end: first_span.map_or(0, |span| span.end),
        severity_rank: severity_rank(&diag.severity),
        code: diag.code.clone(),
        message: diag.message.clone(),
        spans: diag
            .spans
            .iter()
            .map(|span| (span.file.clone(), span.start, span.end, span.label.clone()))
            .collect(),
        help: diag.help.clone(),
        fixes: diag.suggested_fixes.iter().map(fix_sort_key).collect(),
    }
}

fn severity_rank(severity: &Severity) -> u8 {
    match severity {
        Severity::Error => 0,
        Severity::Warning => 1,
        Severity::Note => 2,
    }
}

fn fix_sort_key(fix: &SuggestedFix) -> DiagnosticFixKey {
    DiagnosticFixKey {
        message: fix.message.clone(),
        replacement: fix.replacement.clone(),
        start: fix.start,
        end: fix.end,
    }
}

pub fn format_source(path: &Path, write: bool) -> anyhow::Result<String> {
    let front = run_frontend(path)?;
    if has_errors(&front.diagnostics) {
        anyhow::bail!("cannot format file with diagnostics errors")
    }
    let source = fs::read_to_string(path)?;
    let formatted = crate::formatter::format_source(&source, &path.to_string_lossy())?;
    if write && formatted != source {
        fs::write(path, &formatted)?;
    }
    Ok(formatted)
}

pub fn emit_ir_json(path: &Path) -> anyhow::Result<String> {
    let front = run_frontend(path)?;
    if has_errors(&front.diagnostics) {
        anyhow::bail!("cannot emit IR with diagnostics errors")
    }
    let json = crate::json_text::to_indented(&front.ir)?;
    Ok(json)
}

pub fn build(path: &Path, output: &Path) -> anyhow::Result<PathBuf> {
    build_with_artifact(path, output, BuildArtifact::Exe)
}

pub fn build_with_artifact(
    path: &Path,
    output: &Path,
    artifact: BuildArtifact,
) -> anyhow::Result<PathBuf> {
    build_with_artifact_options(path, output, artifact, false)
}

pub fn build_with_artifact_options(
    path: &Path,
    output: &Path,
    artifact: BuildArtifact,
    debug_info: bool,
) -> anyhow::Result<PathBuf> {
    let project_root = find_project_root(path);
    let link = resolve_native_link_options(&project_root)?;
    let build = cost::Settings {
        artifact: artifact.to_codegen(),
        ..cost::Settings::of_program(&link)
    };
    let checked = run_frontend_for_build(path, FrontendOptions::default(), build, None)?;
    let front = checked.frontend();
    if has_errors(&checked.diagnostics()) {
        anyhow::bail!("build failed due to diagnostics")
    }

    let lowered = checked.lowered();
    let llvm = emit_llvm_from_lowered(
        lowered,
        Some(&front.resolution),
        &path.to_string_lossy(),
        CodegenOptions {
            debug_info,
            debug_variables: debug_info,
            ..CodegenOptions::default()
        },
    )
    .map_err(|_| anyhow::anyhow!("llvm codegen failed"))?;

    let work = WorkDir::new("build")?;
    let output = compile_with_clang_artifact_with_options(
        &llvm.llvm_ir,
        output,
        work.path(),
        artifact.to_codegen(),
        CompileOptions {
            debug_info,
            opt_level: OptimizationLevel::Debug,
            target_triple: None,
            static_link: false,
            link,
        },
    )?;
    Ok(output)
}

pub fn run(path: &Path) -> anyhow::Result<i32> {
    let work = WorkDir::new("run-bin")?;
    let exe = work.path().join("aicore_run_bin");
    let output = build_with_artifact(path, &exe, BuildArtifact::Exe)?;
    let status = Command::new(output).status()?;
    Ok(status.code().unwrap_or(1))
}

pub fn diagnostics_json(path: &Path) -> anyhow::Result<String> {
    let front = run_frontend(path)?;
    Ok(serde_json::to_string_pretty(&front.diagnostics)?)
}

pub fn diagnostics_pretty(diags: &[Diagnostic]) -> String {
    let mut diags = diags.to_vec();
    attach_line_columns(&mut diags);
    let mut out = String::new();
    for d in &diags {
        let sev = match d.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Note => "note",
        };
        out.push_str(&format!(
            "{sev}[{}]: {}\n",
            d.code,
            short_paths_in(&d.message)
        ));
        for span in &d.spans {
            let file = shown_file(&span.file);
            match (span.start_line, span.start_column) {
                (Some(line), Some(column)) => {
                    out.push_str(&format!("  --> {file}:{line}:{column}\n"))
                }
                _ => out.push_str(&format!("  --> {file}:{}-{}\n", span.start, span.end)),
            }
            if let Some(label) = &span.label {
                out.push_str(&format!("      = {}\n", short_paths_in(label)));
            }
        }
        for help in &d.help {
            out.push_str(&format!("      help: {}\n", short_paths_in(help)));
        }
    }
    out
}

impl BuildArtifact {
    fn to_codegen(self) -> ArtifactKind {
        match self {
            BuildArtifact::Exe => ArtifactKind::Exe,
            BuildArtifact::Obj => ArtifactKind::Obj,
            BuildArtifact::Lib => ArtifactKind::Lib,
        }
    }
}

pub(crate) fn resolve_native_link_options(project_root: &Path) -> anyhow::Result<LinkOptions> {
    let native = native_link_config(project_root)?;
    Ok(native_to_link_options(project_root, &native))
}

fn native_to_link_options(project_root: &Path, native: &NativeLinkConfig) -> LinkOptions {
    LinkOptions {
        search_paths: native
            .search_paths
            .iter()
            .map(|path| resolve_native_path(project_root, path))
            .collect(),
        libs: native.libs.clone(),
        objects: native
            .objects
            .iter()
            .map(|path| resolve_native_path(project_root, path))
            .collect(),
    }
}

fn elapsed_ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

fn resolve_native_path(project_root: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        project_root.join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_proofs_stay_with_their_body_and_assumptions() {
        run_on_compiler_stack("aic-test-build-proofs", || {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("app.aic");
            let link = LinkOptions::default();
            let check = |requires: &str, body: &str| {
                let source = format!(
                    "fn f(x: Int) -> Int {requires} ensures result >= 0 {{ {body} }}\n\
                     fn main() -> Int {{ f(0) }}"
                );
                fs::write(&path, source).unwrap();
                let checked = run_frontend_for_build(
                    &path,
                    FrontendOptions::default(),
                    cost::Settings::of_program(&link),
                    None,
                )
                .unwrap();
                assert!(!has_errors(&checked.diagnostics()));
                assert_eq!(checked.verified.is_some(), !CheckedProofs::requested());
                let expected = checked.frontend().lowered();
                let actual = checked.lowered();
                assert_eq!(
                    serde_json::to_vec(&actual).unwrap(),
                    serde_json::to_vec(&expected).unwrap()
                );
                actual
            };
            let proved = check("requires x >= 0", "x");
            let unknown = check("requires x < 10", "x");
            let changed = check("requires x >= 0", "0 - x");
            if !CheckedProofs::requested() {
                let checks = |program: &ir::Program| {
                    let ir::Item::Function(f) = &program.items[0] else {
                        unreachable!()
                    };
                    f.body
                        .stmts
                        .iter()
                        .filter(|s| matches!(s, ir::Stmt::Assert { .. }))
                        .count()
                };
                assert!(checks(&proved) < checks(&unknown));
                assert!(checks(&proved) < checks(&changed));
            }
        })
        .expect("compiler stack");
    }

    #[test]
    fn foreign_targets_and_failed_builds_do_not_keep_clause_proofs() {
        run_on_compiler_stack("aic-test-build-settings", || {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("app.aic");
            fs::write(&path, "fn main() -> Int ensures result == 0 { 0 }").unwrap();
            let link = LinkOptions::default();
            let foreign = LinkOptions {
                objects: vec!["caller.o".into()],
                ..Default::default()
            };
            let ordinary = cost::Settings::of_program(&link);
            for (build, target) in [
                (ordinary.clone(), Some("another-target")),
                (
                    cost::Settings {
                        is_wasm: true,
                        ..ordinary.clone()
                    },
                    None,
                ),
                (
                    cost::Settings {
                        artifact: ArtifactKind::Lib,
                        ..ordinary.clone()
                    },
                    None,
                ),
                (cost::Settings::of_program(&foreign), None),
            ] {
                let checked =
                    run_frontend_for_build(&path, FrontendOptions::default(), build, target)
                        .unwrap();
                assert!(checked.verified.is_none());
            }
            fs::write(&path, "fn main() -> Int ensures result == 0 { 1 }").unwrap();
            let checked =
                run_frontend_for_build(&path, FrontendOptions::default(), ordinary, None).unwrap();
            assert!(has_errors(&checked.diagnostics()));
            assert!(checked.verified.is_none());
        })
        .expect("compiler stack");
    }

    fn stack_hungry_depth(depth: usize) -> usize {
        let frame = std::hint::black_box([depth as u8; 4096]);
        if depth == 0 {
            frame[0] as usize
        } else {
            stack_hungry_depth(depth - 1) + frame[1] as usize
        }
    }

    #[test]
    fn run_on_compiler_stack_fits_recursion_deeper_than_default_thread_stack() {
        // 1024 frames of at least 4 KiB need more than 4 MiB, twice the 2 MiB
        // default of a spawned thread.
        let depth = 1024;
        let sum = run_on_compiler_stack("aic-test-deep", || stack_hungry_depth(depth))
            .expect("spawn compiler thread");
        assert_eq!(sum, (0..=depth).map(|d| d as u8 as usize).sum::<usize>());
    }

    #[test]
    fn run_on_compiler_stack_names_the_thread_and_borrows_caller_data() {
        let input = [1, 2, 3];
        let (name, total) = run_on_compiler_stack("aic-test-name", || {
            let name = std::thread::current().name().map(str::to_string);
            (name, input.iter().sum::<i32>())
        })
        .expect("spawn compiler thread");
        assert_eq!(name.as_deref(), Some("aic-test-name"));
        assert_eq!(total, 6);
    }

    #[test]
    fn run_on_compiler_stack_resumes_panics_on_the_caller() {
        let caught = std::panic::catch_unwind(|| {
            run_on_compiler_stack("aic-test-panic", || -> () { panic!("compiler failed") })
        });
        let payload = caught.expect_err("panic must reach the caller");
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"compiler failed"));
    }
}
