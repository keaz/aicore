//! The programs that `liyana test` compiles and runs, and for `liyana coverage` the
//! functions that they call.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::ast::{decode_internal_const, decode_internal_type_alias};
use crate::codegen::{
    compile_with_clang_artifact_with_options_and_runtime, emit_llvm_of_edited_source, ArtifactKind,
    CodegenOptions, CompileOptions, EditedSource, LinkOptions, OptimizationLevel,
    RuntimeInstrumentationOptions,
};
use crate::count_memory;
use crate::diagnostics::{dedup_diagnostics, Diagnostic};
use crate::driver::{sort_diagnostics, FrontendOptions, FrontendOutput};
use crate::ir;
use crate::sandbox::SandboxPolicy;
use crate::settings;
use crate::span::Span;
use crate::test_functions::PROGRAM_MAIN;
use crate::test_jobs::default_jobs;

mod run;

pub(crate) use run::RunError;

/// How many seconds a test program may run, when nobody says it.
pub const DEFAULT_TIMEOUT: u64 = 60;

/// The C function that a function of a test program calls first.
const CALL_MARK: &str = "aic_test_called";

/// A function that a source file declares.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FunctionId {
    pub file: PathBuf,
    /// `Type::method` for a method.
    pub name: String,
    /// Counts the functions with this name in the file from 0. The test runner
    /// changes the text of a test file, but not the order of its functions.
    pub index: usize,
}

/// Collects the functions that the programs of a test run call.
#[derive(Debug, Clone, Default)]
pub struct CallRecorder {
    pub offline: bool,
    called: Arc<Mutex<BTreeSet<FunctionId>>>,
}

impl CallRecorder {
    pub fn new(offline: bool) -> Self {
        Self {
            offline,
            called: Arc::default(),
        }
    }

    pub fn called(&self) -> BTreeSet<FunctionId> {
        self.called.lock().expect("called functions").clone()
    }
}

/// What the test programs may do in `liyana review`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestSandbox {
    /// No files, no network and no other programs.
    NoRealIo,
    Policy(SandboxPolicy),
}

const NO_REAL_IO: &str = "LIYANA_TEST_NO_REAL_IO";

/// How `liyana test` and `liyana coverage` run the test programs.
#[derive(Debug, Clone)]
pub struct RunSettings {
    /// Collects the functions that the programs call.
    pub recorder: Option<CallRecorder>,
    /// How long a program may run. `None` for as long as it wants.
    pub time_limit: Option<Duration>,
    /// How many programs the runner compiles or runs at the same time.
    pub jobs: NonZeroUsize,
    /// How much clang optimizes the programs.
    pub opt_level: OptimizationLevel,
    /// What the programs may do. `None` for the rules of `liyana test`.
    pub sandbox: Option<TestSandbox>,
    /// The files and the names of the tests to run. `None` for all of them.
    pub only: Option<Arc<BTreeSet<(PathBuf, String)>>>,
    /// The programs count their memory operations, for tests with `#[allocation_limit(N)]`.
    pub count_memory: bool,
    /// The clauses and tests that say nothing, in the files of the tests.
    pub warnings: Arc<Mutex<Vec<Diagnostic>>>,
}

impl RunSettings {
    /// A program may run for `seconds`, or with 0 as long as it wants.
    pub fn with_timeout(seconds: u64) -> Self {
        Self {
            recorder: None,
            time_limit: (seconds > 0).then(|| Duration::from_secs(seconds)),
            jobs: default_jobs(),
            opt_level: OptimizationLevel::Debug,
            sandbox: None,
            only: None,
            count_memory: false,
            warnings: Arc::default(),
        }
    }

    pub(crate) fn is_wanted(&self, file: &Path, name: &str) -> bool {
        let only = self.only.as_ref();
        only.is_none_or(|it| it.contains(&(file.to_path_buf(), name.to_string())))
    }

    pub(crate) fn add_warnings(&self, found: Vec<Diagnostic>) {
        let mut warnings = self.warnings.lock().expect("warnings of the tests");
        warnings.extend(found);
    }

    /// The warnings since the last call, each one once: a file has a program for its tests
    /// and one for its properties, and files can have a module in common.
    pub fn take_warnings(&self) -> Vec<Diagnostic> {
        let mut warnings = self.warnings.lock().expect("warnings of the tests");
        let mut warnings = std::mem::take(&mut *warnings);
        sort_diagnostics(&mut warnings);
        dedup_diagnostics(&mut warnings);
        warnings
    }

    pub(crate) fn frontend_options(&self) -> FrontendOptions {
        let recorder = self.recorder.as_ref();
        FrontendOptions {
            offline: recorder.is_some_and(|recorder| recorder.offline),
        }
    }
}

impl Default for RunSettings {
    fn default() -> Self {
        Self::with_timeout(DEFAULT_TIMEOUT)
    }
}

/// A compiled test program.
#[derive(Debug)]
pub(crate) struct TestProgram {
    exe: PathBuf,
    calls: Option<Calls>,
    time_limit: Option<Duration>,
    sandbox: Option<TestSandbox>,
}

/// The program writes the position in `functions` of each function that it
/// calls to `file`.
#[derive(Debug)]
struct Calls {
    recorder: CallRecorder,
    functions: Vec<FunctionId>,
    file: PathBuf,
}

impl TestProgram {
    /// Compiles `front` to `name` in `work`. The entry file of `front` may be a
    /// changed copy of the test file `source`. The program also has the C files `parts`.
    pub(crate) fn compile(
        front: &FrontendOutput,
        source: &Path,
        edited: Option<&EditedSource>,
        parts: Vec<PathBuf>,
        work: &Path,
        name: &str,
        settings: &RunSettings,
    ) -> anyhow::Result<Self> {
        let mut link = LinkOptions {
            objects: parts,
            ..LinkOptions::default()
        };
        let mut lowered = front.lowered_for(ArtifactKind::Exe, &link);
        let calls = match &settings.recorder {
            Some(recorder) => {
                let file = work.join("calls.txt");
                let functions = mark_functions(front, source, &mut lowered);
                let runtime = work.join("calls.c");
                fs::write(&runtime, mark_runtime(&file, functions.len()))?;
                link.objects.push(runtime);
                Some(Calls {
                    recorder: recorder.clone(),
                    functions,
                    file,
                })
            }
            None => None,
        };
        let llvm = emit_llvm_of_edited_source(
            lowered,
            Some(&front.resolution),
            &front.file,
            CodegenOptions {
                debug_info: settings.count_memory,
                ..CodegenOptions::default()
            },
            edited.map(|edited| (source, edited)),
        )
        .map_err(|diags| anyhow::anyhow!("llvm generation failed: {:#?}", diags))?;
        let mut llvm_ir = llvm.llvm_ir;
        let mut runtime = RuntimeInstrumentationOptions::from_env();
        if settings.count_memory {
            llvm_ir = count_memory::instrument_test(front, source, &llvm_ir)?;
            // A program that counts cannot have another check of its memory.
            runtime = RuntimeInstrumentationOptions {
                count_memory: true,
                check_proofs: runtime.check_proofs,
                ..RuntimeInstrumentationOptions::default()
            };
        }
        let exe = work.join(name);
        let options = CompileOptions {
            opt_level: settings.opt_level,
            link,
            ..CompileOptions::default()
        };
        compile_with_clang_artifact_with_options_and_runtime(
            &llvm_ir,
            &exe,
            work,
            ArtifactKind::Exe,
            options,
            runtime,
        )?;
        Ok(Self {
            exe,
            calls,
            time_limit: settings.time_limit,
            sandbox: settings.sandbox.clone(),
        })
    }

    pub(crate) fn command(&self) -> Command {
        match &self.sandbox {
            Some(TestSandbox::Policy(policy)) => policy.command(&self.exe),
            _ => Command::new(&self.exe),
        }
    }

    /// Runs `command`, which is one of this program.
    pub(crate) fn output(&self, command: &mut Command) -> Result<Output, RunError> {
        // The last word: the environment of `liyana` does not change these rules.
        match &self.sandbox {
            None => {}
            Some(TestSandbox::NoRealIo) => {
                settings::give(command, NO_REAL_IO, "1");
            }
            Some(TestSandbox::Policy(policy)) => {
                settings::give(command, NO_REAL_IO, "0");
                policy.set_permissions(command);
            }
        }
        let output = run::run(command, self.time_limit);
        if let Some(calls) = &self.calls {
            // There is no file when the program called none of the functions.
            let text = fs::read_to_string(&calls.file).unwrap_or_default();
            // A run of another test can be about to write the last line.
            let lines = text.split_inclusive('\n');
            let positions = lines.filter_map(|line| line.strip_suffix('\n')?.parse::<usize>().ok());
            let called = positions.filter_map(|position| calls.functions.get(position));
            let mut all = calls.recorder.called.lock().expect("called functions");
            all.extend(called.cloned());
        }
        output
    }
}

/// The functions with a body that `items` declare, with their names as in
/// `FunctionId`.
///
/// A default body of a trait method is one of them, with the name `Trait::method`.
/// In a loaded program it is a function already.
pub fn declared_functions(
    items: &[ir::Item],
) -> impl Iterator<Item = (Cow<'_, str>, &ir::Function)> {
    let functions = items.iter().flat_map(|item| {
        let (functions, owner) = match item {
            ir::Item::Function(function) => (std::slice::from_ref(function), None),
            ir::Item::Impl(def) => (def.methods.as_slice(), None),
            ir::Item::Trait(def) => (def.methods.as_slice(), Some(&def.name)),
            ir::Item::Struct(_) | ir::Item::Enum(_) | ir::Item::Effect(_) => (&[][..], None),
        };
        functions.iter().map(move |function| (owner, function))
    });
    functions
        .filter(|(owner, function)| {
            !function.is_extern
                && !function.is_intrinsic
                && !function.is_const
                && decode_internal_type_alias(&function.name).is_none()
                && decode_internal_const(&function.name).is_none()
                && !matches!(
                    function.default_method,
                    ir::DefaultMethod::Inherited | ir::DefaultMethod::Contract
                )
                && (owner.is_none() || function.default_method == ir::DefaultMethod::WithBody)
        })
        .map(|(owner, function)| {
            let name = match owner {
                Some(owner) => Cow::Owned(format!("{owner}::{}", function.name)),
                None => crate::type_names::written(&function.name),
            };
            (name, function)
        })
}

/// Gives the functions of one program their ids.
#[derive(Debug, Default)]
pub struct FunctionIds(BTreeMap<(PathBuf, String), usize>);

impl FunctionIds {
    pub fn next(&mut self, file: &Path, name: &str) -> FunctionId {
        let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
        let count = self.0.entry((file.clone(), name.to_string())).or_default();
        *count += 1;
        FunctionId {
            file,
            name: name.to_string(),
            index: *count - 1,
        }
    }
}

/// Lets each function of `lowered` that is not one of `std` report its call,
/// and returns these functions in the order of their marks.
fn mark_functions(
    front: &FrontendOutput,
    source: &Path,
    lowered: &mut ir::Program,
) -> Vec<FunctionId> {
    let mut ids = FunctionIds::default();
    let mut functions = Vec::new();
    let mut marks = BTreeMap::new();
    let same_file = |left: &str, right: &str| {
        left == right || fs::canonicalize(left).ok() == fs::canonicalize(right).ok()
    };
    for (item, module) in front.ir.items.iter().zip(&front.item_modules) {
        let file = match module {
            Some(module) if module[0] == "std" => continue,
            Some(module) => front.module_files.get(&module.join(".")),
            None => None,
        };
        let file = file.filter(|file| !same_file(file, &front.file));
        let file = file.map_or(source, Path::new);
        for (name, function) in declared_functions(std::slice::from_ref(item)) {
            let name = match &*name {
                PROGRAM_MAIN => "main",
                name => name,
            };
            marks.insert(function.symbol, functions.len());
            functions.push(ids.next(file, name));
        }
    }

    // No other node has these ids: the parser counts from 0, and the checker
    // down from the last id.
    let mut next_node = ir::NodeId::SYNTHETIC_FLOOR;
    let mut node = || {
        next_node -= 1;
        ir::NodeId(next_node)
    };
    for item in &mut lowered.items {
        let functions = match item {
            ir::Item::Function(function) => std::slice::from_mut(function),
            ir::Item::Impl(def) => def.methods.as_mut_slice(),
            ir::Item::Struct(_) | ir::Item::Enum(_) | ir::Item::Trait(_) | ir::Item::Effect(_) => {
                continue
            }
        };
        for function in functions {
            let Some(mark) = marks.get(&function.symbol) else {
                continue;
            };
            let span = function.span;
            let mut expr = |kind| ir::Expr {
                node: node(),
                kind,
                span,
            };
            let call = ir::ExprKind::Call {
                is_path: false,
                callee: Box::new(expr(ir::ExprKind::Var(CALL_MARK.to_string()))),
                args: vec![expr(ir::ExprKind::Int(*mark as u128, None))],
                arg_names: Vec::new(),
                symbol: None,
                type_args: Vec::new(),
            };
            let expr = expr(call);
            function.body.stmts.insert(0, ir::Stmt::Expr { expr, span });
        }
    }
    let declaration = mark_declaration(lowered);
    lowered.items.push(ir::Item::Function(declaration));
    functions
}

/// `extern "C" fn aic_test_called(function: Int) -> ()`.
fn mark_declaration(program: &mut ir::Program) -> ir::Function {
    let mut type_id = |repr: &str| {
        if let Some(ty) = program.types.iter().find(|ty| ty.repr == repr) {
            return ty.id;
        }
        let last = program.types.iter().map(|ty| ty.id.0).max();
        let id = ir::TypeId(last.map_or(0, |last| last + 1));
        let repr = repr.to_string();
        program.types.push(ir::TypeDef { id, repr });
        id
    };
    let (int, unit) = (type_id("Int"), type_id("()"));
    let last = program.symbols.iter().map(|symbol| symbol.id.0).max();
    let symbol = last.map_or(0, |last| last + 1);
    let span = Span::new(0, 0);
    ir::Function {
        symbol: ir::SymbolId(symbol),
        name: CALL_MARK.to_string(),
        visibility: crate::ast::Visibility::Private,
        attrs: Vec::new(),
        is_async: false,
        is_unsafe: false,
        is_extern: true,
        extern_abi: Some("C".to_string()),
        is_intrinsic: false,
        intrinsic_abi: None,
        is_total: false,
        is_const: false,
        default_method: ir::DefaultMethod::None,
        generics: Vec::new(),
        effect_variables: Vec::new(),
        params: vec![ir::Param {
            symbol: ir::SymbolId(symbol + 1),
            name: "function".to_string(),
            attrs: Vec::new(),
            ty: int,
            mutable_receiver: false,
            span,
        }],
        ret_type: unit,
        effects: Vec::new(),
        capabilities: Vec::new(),
        requires: None,
        ensures: None,
        requires_clause_count: 0,
        ensures_clause_count: 0,
        body: ir::Block {
            node: ir::NodeId(ir::NodeId::SYNTHETIC_FLOOR),
            stmts: Vec::new(),
            tail: None,
            span,
        },
        span,
    }
}

/// The C code of `aic_test_called`. It writes at the first call of a function
/// and not at the end of the process, so that no kind of end loses a call.
fn mark_runtime(file: &Path, functions: usize) -> String {
    let path = file.to_string_lossy();
    let path = path.bytes().map(|byte| format!("\\{byte:03o}"));
    let path = path.collect::<String>();
    let size = functions.max(1);
    format!(
        "#include <stdint.h>\n#include <stdio.h>\n\nstatic unsigned char called[{size}];\n\nvoid {CALL_MARK}(int64_t function) {{\n    if (__atomic_exchange_n(&called[function], 1, __ATOMIC_RELAXED)) {{\n        return;\n    }}\n    FILE* file = fopen(\"{path}\", \"ab\");\n    if (file != NULL) {{\n        fprintf(file, \"%lld\\n\", (long long)function);\n        fclose(file);\n    }}\n}}\n"
    )
}
