#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::io::{BufRead, BufWriter, StdoutLock, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, ExitStatus, Stdio};
use std::time::Instant;

mod coverage;
mod profile;

use aicore::api_conformance;
use aicore::attr_test_runner::run_attribute_tests_with_settings;
use aicore::behavior_diff;
use aicore::build_cache::BuildCache;
use aicore::checkpoint;
use aicore::checks;
use aicore::cli_contract::{
    contract_json, parse_protocol_flag, CLI_JSON_PROTOCOL_DEFAULT_VERSION, EXIT_DIAGNOSTIC_ERROR,
    EXIT_INTERNAL_ERROR, EXIT_OK, EXIT_USAGE_ERROR,
};
use aicore::codegen::{
    compile_with_clang_artifact_with_options, compile_with_clang_artifact_with_options_and_runtime,
    emit_llvm_from_lowered, llvm_text, ArtifactKind, CodegenOptions, CompileOptions, EnumStorage,
    FunctionSet, LinkOptions, OptimizationLevel, RuntimeInstrumentationOptions,
};
use aicore::context_query;
use aicore::contracts::trial::Trial;
use aicore::cost::compare::{self, Comparison};
use aicore::cost::evidence;
use aicore::cost::report as ownership_report;
use aicore::cost::{Profile, Settings};
use aicore::count_memory;
use aicore::daemon::{self, compute_input_fingerprint, DAEMON_PROTOCOL_VERSION};
use aicore::diag_fixes::apply_safe_fixes;
use aicore::diagnostic_explain::{explain, explain_text};
use aicore::diagnostics::{
    short_paths_in, show_relative_paths, Diagnostic, DiagnosticError, Severity,
};
use aicore::docgen::{generate_docs, DocFormat};
use aicore::driver::{
    diagnostics_pretty, has_errors, run_frontend_for_build, run_frontend_with_options,
    run_frontend_without_tests, run_on_compiler_stack, sort_and_cap_diagnostics, sort_diagnostics,
    CappedDiagnostics, FrontendOptions, FrontendOutput,
};
use aicore::format_files::{format_path, not_verified_message, Outcome};
use aicore::formatter::format_program;
use aicore::full_check::{complete_check, Steps};
use aicore::intrinsic_verifier::verify_intrinsics;
use aicore::ir::migrate_json_to_current;
use aicore::lsp;
use aicore::machine_paths::canonical_machine_path;
use aicore::metrics::{self, MetricsThresholdOverrides};
use aicore::migration::{run_migration, write_report as write_migration_report};
use aicore::ownership::{render_share_report, ShareEntry};
use aicore::package_check::{check_package_entries, packages_of};
use aicore::package_loader::{check_input, ON_DISK};
use aicore::package_registry::{
    install_with_options as pkg_install_with_options,
    publish_with_options as pkg_publish_with_options,
    search_with_options as pkg_search_with_options, RegistryClientOptions,
};
use aicore::package_workflow::{
    generate_and_write_lockfile_with, metrics_thresholds_for_input, native_link_config,
    workspace_build_plan, workspace_manifest_path, NativeLinkConfig, PackageOptions,
};
use aicore::parser;
use aicore::patch_protocol::{self, PatchMode};
use aicore::perf_gate::{
    build_trend_report, host_target_label, load_budget, load_compare_baseline, run_perf_gate,
};
use aicore::port_forms;
use aicore::port_tables;
use aicore::project::{init_project, InitResult};
use aicore::project_root::{create_ignored_dir, find_project_root, project_dir, relative_path};
use aicore::property_test_runner::run_property_tests_with_settings;
use aicore::review;
use aicore::sandbox::{
    load_policy as load_sandbox_policy, run_with_policy, SandboxPolicy, SandboxProfile,
};
use aicore::sarif::diagnostics_to_sarif;
use aicore::scaffold;
use aicore::selfhost_mode::{normalize_selfhost_mode, selfhost_evidence_problems};
use aicore::semantic_diff;
use aicore::session;
use aicore::std_policy::{
    collect_std_api_snapshot, compare_snapshots, default_std_root, StdApiSnapshot,
    CHANGES_SCHEMA_VERSION, MODES_SCHEMA_VERSION, VISIBILITY_SCHEMA_VERSION,
};
use aicore::suggest_contracts::{self, SuggestContractsResponse};
use aicore::symbol_query;
use aicore::synthesize;
use aicore::telemetry;
use aicore::test_harness::{run_harness_with_settings, GoldenMode, HarnessMode, ReplayMetadata};
use aicore::test_jobs::default_jobs;
use aicore::test_program::{RunSettings, DEFAULT_TIMEOUT};
use aicore::testgen;
use aicore::toolchain::install_std;
use aicore::trust;
use aicore::type_names::shown_string;
use aicore::unused_analysis::PackageItems;
use aicore::work_dir::WorkDir;
use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};
use sha2::Digest;

const DEFAULT_MAX_ERRORS: usize = 20;
const GRAMMAR_VERSION: &str = "mvp-grammar-v8";
const GRAMMAR_FORMAT: &str = "ebnf";
const GRAMMAR_SOURCE_PATH: &str = "docs/grammar.ebnf";
const GRAMMAR_SOURCE_CONTRACT_PATH: &str = "docs/reference/syntax.md";
const GRAMMAR_EBNF: &str = include_str!("../docs/grammar.ebnf");
const AST_RESPONSE_VERSION: &str = "1.0";

#[derive(Parser)]
#[command(name = "aic", version, about = "AICore compiler")]
struct Cli {
    /// Only for the comparison of two compilers: the files of diagnostics have names from the
    /// current folder, and `std/` for those of the standard library
    #[arg(long, global = true, hide = true)]
    relative_paths: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Init {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    Setup {
        #[arg(long, value_name = "PATH")]
        std_root: Option<PathBuf>,
    },
    /// Show or remove the results of earlier builds, which all projects share
    Cache {
        #[command(subcommand)]
        command: Option<CacheCommand>,
    },
    Check {
        #[arg(default_value = ".")]
        input: PathBuf,
        #[arg(long, conflicts_with = "sarif")]
        json: bool,
        #[arg(long, conflicts_with = "json")]
        sarif: bool,
        #[arg(long, conflicts_with_all = ["json", "sarif"])]
        show_holes: bool,
        /// Report where a value gets a second owner, and why
        #[arg(long, conflicts_with_all = ["sarif", "show_holes"])]
        report_shares: bool,
        /// List which functions without effects stop when `aic check` tries a few calls, for
        /// which arguments, and which ones did not run. This
        /// proves nothing: `--show-checks` lists the places that are not proved
        #[arg(long, conflicts_with_all = ["sarif", "show_holes", "report_shares"])]
        show_panics: bool,
        /// Report what each function can cost: memory, copies and owners; `full` also
        /// has the places in the functions
        #[arg(
            long,
            value_name = "FORM",
            value_enum,
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "short",
            conflicts_with_all = ["sarif", "show_holes", "report_shares", "show_panics"]
        )]
        report_ownership: Option<ReportForm>,
        /// Only this function in the ownership report, with all that is known about it
        #[arg(long, value_name = "NAME", requires = "report_ownership")]
        function: Option<String>,
        /// The build that the ownership report is for: an executable (the default) or a
        /// library for C code
        #[arg(long, value_enum, requires = "report_ownership")]
        profile: Option<ReportProfile>,
        /// List the places that can stop the program and that the compiler does not prove;
        /// `all` also has the proved ones. This option lists what is not proved, and
        /// `--show-panics` lists what a run has shown
        #[arg(
            long,
            value_name = "FORM",
            value_enum,
            num_args = 0..=1,
            require_equals = true,
            default_missing_value = "open",
            conflicts_with_all = ["sarif", "show_holes", "report_shares", "report_ownership", "show_panics"]
        )]
        show_checks: Option<ChecksForm>,
        /// Report what the program believes without a proof: C functions, `unsafe` code,
        /// accepted places, checks at run time, packages that are not strict, and how many
        /// functions of the runtime it reaches
        #[arg(long, conflicts_with_all = ["sarif", "show_holes", "report_shares", "report_ownership", "show_panics", "show_checks"])]
        trust: bool,
        /// Ask the program z3 about contracts and operations, and show arguments that break them
        #[arg(long)]
        solver: bool,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        warn_unused: bool,
        #[arg(
            long,
            value_name = "N",
            default_value_t = DEFAULT_MAX_ERRORS,
            value_parser = parse_max_errors
        )]
        max_errors: usize,
    },
    Ast {
        #[arg(default_value = "src/main.aic")]
        input: PathBuf,
        #[arg(long, required = true)]
        json: bool,
        #[arg(long)]
        offline: bool,
    },
    Impact {
        function: String,
        #[arg(default_value = "src/main.aic")]
        input: PathBuf,
        #[arg(long)]
        offline: bool,
    },
    SuggestEffects {
        input: PathBuf,
        #[arg(long)]
        offline: bool,
    },
    SuggestContracts {
        input: PathBuf,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        offline: bool,
    },
    ValidateCall {
        target: String,
        #[arg(long = "arg", value_name = "TYPE")]
        arg_types: Vec<String>,
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long)]
        offline: bool,
    },
    ValidateType {
        type_expr: String,
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long)]
        offline: bool,
    },
    Suggest {
        #[arg(long)]
        partial: String,
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(
            long,
            value_name = "N",
            default_value_t = 10,
            value_parser = parse_positive_usize
        )]
        limit: usize,
    },
    Context {
        #[arg(long = "for", value_name = "TARGET", num_args = 1..)]
        target: Vec<String>,
        #[arg(long, value_name = "N", default_value_t = 1, value_parser = parse_positive_usize)]
        depth: usize,
        /// The largest number of dependencies, callers and related tests, each.
        #[arg(long, value_name = "N", value_parser = parse_positive_usize)]
        limit: Option<usize>,
        /// Gives the next page of one section. The cursor is the `next_cursor` of an answer of
        /// version 1.1. The target, the depth and the project have to be the same.
        #[arg(long, value_name = "CURSOR")]
        cursor: Option<context_query::Cursor>,
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// The version of the JSON answer. From 1.1 on, it says how much of each section it has.
        #[arg(long, value_name = "VERSION", default_value = "1.0", value_parser = parse_protocol_flag)]
        protocol: &'static str,
        /// Also says what a call of the function can cost, and whether the program keeps the
        /// promises of its attributes. The JSON answer then has version 1.2.
        #[arg(long)]
        ownership: bool,
        #[arg(long)]
        json: bool,
    },
    Query {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long, value_enum)]
        kind: Option<QueryKindArg>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        module: Option<String>,
        #[arg(long, value_name = "EFFECT", value_delimiter = ',')]
        effects: Vec<String>,
        #[arg(long)]
        has_contract: bool,
        #[arg(long)]
        has_invariant: bool,
        #[arg(long, value_name = "TYPE_PARAM")]
        generic_over: Option<String>,
        #[arg(long)]
        has_requires: bool,
        #[arg(long)]
        has_ensures: bool,
        #[arg(long, value_name = "N", value_parser = parse_positive_usize)]
        limit: Option<usize>,
        #[arg(long)]
        strict_index: bool,
        /// Also says for each function what a call can cost, and whether the program keeps the
        /// promises of its attributes. The JSON answer then has version 1.2.
        #[arg(long)]
        ownership: bool,
        #[arg(long)]
        json: bool,
    },
    Symbols {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long, value_enum, default_value = "text")]
        format: SymbolsFormatArg,
        #[arg(long)]
        strict_index: bool,
        #[arg(long, conflicts_with = "format")]
        json: bool,
    },
    Scaffold {
        #[command(subcommand)]
        command: ScaffoldSubcommand,
        #[arg(long, global = true)]
        json: bool,
    },
    Synthesize {
        #[arg(long, value_enum)]
        from: SynthesizeFromArg,
        target: String,
        #[arg(long, default_value = ".")]
        project: PathBuf,
        /// Also write the artifacts to files below this folder.
        #[arg(long)]
        emit_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    Patch {
        #[arg(long, conflicts_with = "apply", required_unless_present = "apply")]
        preview: bool,
        #[arg(long, conflicts_with = "preview", required_unless_present = "preview")]
        apply: bool,
        #[arg(long, default_value = ".")]
        project: PathBuf,
        patch: PathBuf,
        /// The version of the answer. From 1.1 on, a preview gives a receipt, and an apply
        /// needs it and writes nothing when the project changed after the preview.
        #[arg(long, value_name = "VERSION", default_value = "1.0", value_parser = parse_protocol_flag)]
        protocol: &'static str,
        #[arg(long)]
        json: bool,
    },
    Coverage {
        #[arg(default_value = ".")]
        input: PathBuf,
        #[arg(long)]
        check: bool,
        #[arg(
            long,
            value_name = "PCT",
            default_value_t = 0.0,
            value_parser = parse_coverage_percent
        )]
        min: f64,
        #[arg(long)]
        report: Option<PathBuf>,
        #[arg(long)]
        offline: bool,
        /// The most seconds for each run of a test program; 0 for no limit.
        #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_TIMEOUT)]
        timeout: u64,
    },
    Metrics {
        #[arg(default_value = "src/main.aic")]
        input: PathBuf,
        #[arg(long)]
        check: bool,
        #[arg(long, value_name = "N", value_parser = parse_positive_u32)]
        max_cyclomatic: Option<u32>,
    },
    Bench {
        #[arg(long, default_value = "benchmarks/service_baseline/budget.v1.json")]
        budget: PathBuf,
        #[arg(short, long, default_value = "bench.json")]
        output: PathBuf,
        #[arg(long, value_name = "BASELINE_JSON")]
        compare: Option<PathBuf>,
    },
    Diag {
        #[command(subcommand)]
        command: Option<DiagSubcommand>,
        #[arg(default_value = ".")]
        input: PathBuf,
        #[arg(long, conflicts_with = "sarif")]
        json: bool,
        #[arg(long, conflicts_with = "json")]
        sarif: bool,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        warn_unused: bool,
    },
    Explain {
        code: String,
        #[arg(long)]
        json: bool,
    },
    Fmt {
        #[arg(default_value = "src/main.aic")]
        input: PathBuf,
        #[arg(long)]
        check: bool,
    },
    /// Only for the comparison of two compilers: the tokens of a file, or of each file below a
    /// folder
    #[command(hide = true)]
    Tokens(FormArgs),
    /// Only for the comparison of two compilers: the syntax tree of a file, or of each file
    /// below a folder, without the results of later steps
    #[command(hide = true)]
    Syntax(FormArgs),
    /// Only for the comparison of two compilers: the modules of a program and what their names
    /// stand for
    #[command(hide = true)]
    Names(FormArgs),
    Ir {
        #[arg(default_value = "src/main.aic")]
        input: PathBuf,
        #[arg(long, value_enum, default_value = "json")]
        emit: EmitKind,
        #[arg(long)]
        offline: bool,
    },
    IrMigrate {
        #[arg(default_value = "ir.json")]
        input: PathBuf,
    },
    Migrate {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        report: Option<PathBuf>,
    },
    Lock {
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Do not ask a git repository: use the commits of the old aic.lock and the cache
        #[arg(long)]
        offline: bool,
    },
    Pkg {
        #[command(subcommand)]
        command: PkgCommand,
    },
    Build {
        #[arg(default_value = "src/main.aic")]
        input: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long, value_enum, default_value = "exe")]
        artifact: BuildArtifact,
        #[arg(long, value_enum)]
        target: Option<BuildTarget>,
        #[arg(long)]
        static_link: bool,
        #[arg(long)]
        debug_info: bool,
        /// Translate all functions, also those that nothing calls. A build leaves them
        /// out, so it does not report what the code generator cannot translate in them.
        #[arg(long)]
        all_functions: bool,
        #[command(flatten)]
        level: LevelArgs,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        verify_hash: Option<String>,
        #[arg(long)]
        manifest: Option<PathBuf>,
        /// Build a program that counts its memory operations and writes a report when it ends
        #[arg(long)]
        count_memory: bool,
        /// Take each block of memory from the allocator of the system, for tools that look at
        /// blocks or replace the allocator. Without it, small blocks come from the runtime
        #[arg(long)]
        system_allocator: bool,
        /// Only for the comparison of two compilers: print the LLVM text that `clang` gets for
        /// this build, and do not start `clang`
        #[arg(long, hide = true, conflicts_with_all = ["output", "verify_hash", "manifest", "count_memory"])]
        emit_llvm: bool,
        /// Only for the maintainers of AICore: the compiler that builds the source of the self-host demonstrator. Every program needs `reference`, which is the default
        #[arg(long, value_enum)]
        compiler_mode: Option<BuildCompilerModeArg>,
    },
    Doc {
        #[arg(default_value = "src/main.aic")]
        input: PathBuf,
        #[arg(short, long, default_value = "docs/api")]
        output: PathBuf,
        #[arg(long, value_enum, default_value = "all")]
        format: DocFormatArg,
        #[arg(long)]
        offline: bool,
    },
    StdCompat {
        #[arg(long)]
        check: bool,
        #[arg(long, default_value = "docs/std-api-baseline.json")]
        baseline: PathBuf,
    },
    VerifyIntrinsics {
        #[arg(default_value = "std")]
        input: PathBuf,
        #[arg(long)]
        json: bool,
    },
    #[command(group(ArgGroup::new("what").required(true)))]
    Diff {
        /// Compare what two versions of a program declare
        #[arg(long, group = "what", requires_all = ["old_file", "new_file"])]
        semantic: bool,
        /// Compare two reports of `aic check --report-ownership --json`: which function
        /// costs more now, and why
        #[arg(long, group = "what", requires_all = ["before", "after"])]
        ownership: bool,
        /// Call the changed functions without effects in two versions of a program, and
        /// show the results that are different
        #[arg(long, group = "what", requires_all = ["old_file", "new_file"])]
        behavior: bool,
        #[arg(long, conflicts_with_all = ["ownership", "behavior"])]
        fail_on_breaking: bool,
        /// The report of the old version
        #[arg(long, value_name = "REPORT", conflicts_with_all = ["semantic", "behavior"])]
        before: Option<PathBuf>,
        /// The report of the new version
        #[arg(long, value_name = "REPORT", conflicts_with_all = ["semantic", "behavior"])]
        after: Option<PathBuf>,
        /// End with exit code 1 when a function costs more now
        #[arg(long, conflicts_with_all = ["semantic", "behavior"])]
        fail_on_regression: bool,
        /// End with exit code 1 when a call has another result now. A change of the
        /// contract does not count: see `--semantic --fail-on-breaking`
        #[arg(long, conflicts_with_all = ["semantic", "ownership"])]
        fail_on_difference: bool,
        /// The most steps of one call with `--behavior`. All calls of a function have 25
        /// times as many
        #[arg(
            long,
            value_name = "N",
            conflicts_with_all = ["semantic", "ownership"],
            default_value_t = behavior_diff::DEFAULT_MAX_STEPS,
            value_parser = clap::value_parser!(u32).range(1..)
        )]
        max_steps: u32,
        #[arg(long, conflicts_with = "semantic")]
        json: bool,
        #[arg(conflicts_with = "ownership")]
        old_file: Option<PathBuf>,
        #[arg(conflicts_with = "ownership")]
        new_file: Option<PathBuf>,
    },
    /// Compare a change with a commit: contracts, tests, callers and what the code may do.
    /// Exit code 0: nothing to decide; 1: findings; 3: a check has no answer
    Review {
        /// The folder of the project
        #[arg(default_value = ".")]
        path: PathBuf,
        /// The commit, the branch or the tag to compare with
        #[arg(long, value_name = "REVISION")]
        base: String,
        /// Review this commit, and not the files of the checkout
        #[arg(long, value_name = "REVISION")]
        head: Option<String>,
        #[arg(long)]
        json: bool,
        /// Ask `z3` about the contracts too
        #[arg(long)]
        solver: bool,
        #[arg(long)]
        offline: bool,
        /// The most seconds for each run of a test program
        #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_TIMEOUT, value_parser = clap::value_parser!(u64).range(1..))]
        timeout: u64,
        #[arg(long)]
        seed: Option<u64>,
        /// The most steps of one call when a changed function runs in both versions
        #[arg(
            long,
            value_name = "N",
            default_value_t = behavior_diff::DEFAULT_MAX_STEPS,
            value_parser = clap::value_parser!(u32).range(1..)
        )]
        max_steps: u32,
        /// Accept the finding with this id. Each one needs a `--reason`
        #[arg(long, value_name = "ID", requires = "reason")]
        accept: Vec<String>,
        /// Why the finding is accepted
        #[arg(long, value_name = "TEXT", requires = "accept")]
        reason: Vec<String>,
        /// The policy for the tests: a path in the project. The base decides what it says
        #[arg(long, value_name = "PATH")]
        sandbox_config: Option<String>,
        /// A report of another tool about the same two versions
        #[arg(long, value_name = "FILE")]
        evidence: Vec<PathBuf>,
        /// A report with this name has to be there
        #[arg(long, value_name = "NAME")]
        require_evidence: Vec<String>,
        /// The change repairs a defect: a new test has to fail on the base
        #[arg(long)]
        bug_fix: bool,
    },
    Lsp,
    Daemon,
    Repl {
        #[arg(long)]
        json: bool,
    },
    Test {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long, value_enum, default_value = "all")]
        mode: TestModeArg,
        #[arg(long)]
        filter: Option<String>,
        #[arg(long, value_name = "N")]
        seed: Option<u64>,
        #[arg(long, value_name = "ID_OR_ARTIFACT")]
        replay: Option<String>,
        /// The folder for `test_results.json` and the replay files [default:
        /// `.aic-cache/test` in the project].
        #[arg(long, value_name = "DIR")]
        output_dir: Option<PathBuf>,
        #[arg(long)]
        json: bool,
        #[arg(long, conflicts_with = "check_golden")]
        update_golden: bool,
        #[arg(long, conflicts_with = "update_golden")]
        check_golden: bool,
        /// The most seconds for each run of a test program; 0 for no limit.
        #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_TIMEOUT)]
        timeout: u64,
        /// How many programs to compile or run at the same time; without it, as many as
        /// the machine has cores.
        #[arg(long, value_name = "N")]
        jobs: Option<NonZeroUsize>,
        #[command(flatten)]
        level: LevelArgs,
    },
    Testgen {
        #[arg(long, value_enum)]
        strategy: TestgenStrategyArg,
        #[arg(long = "for", value_name = "TARGET", num_args = 1..)]
        target: Vec<String>,
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long, value_name = "DIR")]
        emit_dir: Option<PathBuf>,
        #[arg(long, value_name = "N", default_value_t = 0)]
        seed: u64,
        /// Let `z3` look for arguments with which the function breaks a contract.
        #[arg(long)]
        solver: bool,
        #[arg(long)]
        json: bool,
    },
    Checkpoint {
        #[command(subcommand)]
        command: CheckpointSubcommand,
        #[arg(long, global = true)]
        json: bool,
    },
    Session {
        #[command(subcommand)]
        command: SessionSubcommand,
        #[arg(long, global = true)]
        json: bool,
    },
    Contract {
        #[arg(long)]
        json: bool,
        #[arg(long = "accept-version", value_delimiter = ',')]
        accept_versions: Vec<String>,
    },
    // For `scripts/port/tables.py`, and no part of the contract of the command line.
    #[command(hide = true)]
    PortTables,
    Grammar {
        #[arg(long, conflicts_with = "json", required_unless_present = "json")]
        ebnf: bool,
        #[arg(long, conflicts_with = "ebnf", required_unless_present = "ebnf")]
        json: bool,
    },
    Debug {
        #[command(subcommand)]
        command: DebugSubcommand,
    },
    Run(RunArgs),
}

#[derive(Debug, Args)]
struct RunArgs {
    #[arg(default_value = "src/main.aic")]
    input: PathBuf,
    #[arg(long)]
    offline: bool,
    #[command(flatten)]
    level: LevelArgs,
    /// End with the exit code of the program, or with 128 and the number of the signal that
    /// ended it. Without this option, 1 stands for each program that does not end with 0.
    #[arg(long)]
    propagate_exit_code: bool,
    #[arg(long, value_enum, default_value = "none")]
    sandbox: SandboxProfileArg,
    #[arg(long)]
    sandbox_config: Option<PathBuf>,
    #[arg(long)]
    profile: bool,
    #[arg(long, default_value = "profile.json", requires = "profile")]
    profile_output: PathBuf,
    /// Count the memory operations of the program: allocations, copies, references.
    #[arg(long, conflicts_with_all = ["check_leaks", "asan", "tsan"])]
    count_memory: bool,
    /// The file for the report of `--count-memory`
    #[arg(long, value_name = "FILE", default_value = count_memory::DEFAULT_OUTPUT, requires = "count_memory")]
    count_memory_output: PathBuf,
    /// Take each block of memory from the allocator of the system, as in `aic build`
    #[arg(long)]
    system_allocator: bool,
    #[arg(long)]
    check_leaks: bool,
    #[arg(long)]
    asan: bool,
    #[arg(long, conflicts_with = "asan")]
    tsan: bool,
    /// Borrow nothing and hand nothing over, so that every copy of a value
    /// is counted. The memory gates compare a program with this build of it.
    #[arg(long, hide = true)]
    count_every_copy: bool,
    #[arg(last = true, allow_hyphen_values = true)]
    args: Vec<String>,
}

// How much clang optimizes a program. A comment with `///` would become the first line of
// the help of each command with these options.
#[derive(Debug, Clone, Copy, Args)]
struct LevelArgs {
    /// Optimize the program: `-O2`, when there is no `-O`.
    #[arg(long)]
    release: bool,
    /// How much to optimize the program: 0, 1, 2 or 3; without `--release`, the default is 1, or 0 for a large program.
    #[arg(short = 'O', long = "opt-level", value_name = "LEVEL")]
    opt_level: Option<OptimizationLevel>,
}

impl LevelArgs {
    /// The level that the user asks for.
    fn chosen(self) -> Option<OptimizationLevel> {
        let release = self.release.then_some(OptimizationLevel::O2);
        self.opt_level.or(release)
    }
}

#[derive(Args)]
struct FormArgs {
    #[arg(default_value = "src/main.aic")]
    input: PathBuf,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum EmitKind {
    Json,
    Text,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ReportForm {
    Short,
    Full,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ChecksForm {
    Open,
    All,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ReportProfile {
    Program,
    Library,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum BuildArtifact {
    Exe,
    Obj,
    Lib,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum BuildCompilerModeArg {
    /// The Rust compiler
    Reference,
    /// The self-host demonstrator, to examine it. Its programs can give wrong results
    Experimental,
    /// The same as `supported`
    Selfhost,
    /// The self-host demonstrator, only for the source in `compiler/aic/`, when its gates passed
    Supported,
    /// The same as `supported`
    Default,
    /// The same as `reference`
    Fallback,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum BuildTarget {
    #[value(name = "x86_64-linux")]
    X8664Linux,
    #[value(name = "aarch64-linux")]
    Aarch64Linux,
    #[value(name = "x86_64-macos")]
    X8664Macos,
    #[value(name = "aarch64-macos")]
    Aarch64Macos,
    #[value(name = "x86_64-windows")]
    X8664Windows,
    #[value(name = "wasm32")]
    Wasm32,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum DocFormatArg {
    All,
    Html,
    Markdown,
    Json,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum QueryKindArg {
    Function,
    Struct,
    Enum,
    Variant,
    Trait,
    Impl,
    Effect,
    Type,
    Const,
    Module,
}

impl QueryKindArg {
    fn to_symbol_kind(self) -> symbol_query::SymbolKind {
        match self {
            QueryKindArg::Function => symbol_query::SymbolKind::Function,
            QueryKindArg::Struct => symbol_query::SymbolKind::Struct,
            QueryKindArg::Enum => symbol_query::SymbolKind::Enum,
            QueryKindArg::Variant => symbol_query::SymbolKind::Variant,
            QueryKindArg::Trait => symbol_query::SymbolKind::Trait,
            QueryKindArg::Impl => symbol_query::SymbolKind::Impl,
            QueryKindArg::Effect => symbol_query::SymbolKind::Effect,
            QueryKindArg::Type => symbol_query::SymbolKind::Type,
            QueryKindArg::Const => symbol_query::SymbolKind::Const,
            QueryKindArg::Module => symbol_query::SymbolKind::Module,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SymbolsFormatArg {
    Text,
    Json,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SynthesizeFromArg {
    Spec,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum TestModeArg {
    All,
    RunPass,
    CompileFail,
    Golden,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum TestgenStrategyArg {
    Boundary,
    InvariantViolation,
    ExhaustiveMatch,
    EffectCoverage,
    Property,
}

#[derive(Debug, Clone, Subcommand)]
enum DiagSubcommand {
    #[command(name = "apply-fixes")]
    ApplyFixes {
        #[arg(default_value = ".")]
        input: PathBuf,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        offline: bool,
        #[arg(long)]
        warn_unused: bool,
    },
}

#[derive(Debug, Clone, Subcommand)]
enum DebugSubcommand {
    Dap {
        #[arg(long, value_name = "PATH")]
        adapter: Option<PathBuf>,
        #[arg(last = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Debug, Clone, Subcommand)]
enum ScaffoldSubcommand {
    Struct {
        name: String,
        #[arg(long = "field", value_name = "NAME:TYPE")]
        fields: Vec<String>,
        #[arg(long = "with-invariant")]
        with_invariant: Option<String>,
        #[arg(last = true, value_name = "FIELDS")]
        inline_fields: Vec<String>,
    },
    Enum {
        name: String,
        #[arg(long = "variant", value_name = "NAME[:TYPE]")]
        variants: Vec<String>,
        #[arg(last = true, value_name = "VARIANTS")]
        inline_variants: Vec<String>,
    },
    #[command(name = "fn")]
    Fn {
        name: String,
        #[arg(long = "param", value_name = "NAME:TYPE")]
        params: Vec<String>,
        #[arg(long = "return", default_value = "Unit", value_name = "TYPE")]
        return_type: String,
        #[arg(long = "effect", value_name = "EFFECT", value_delimiter = ',')]
        effects: Vec<String>,
        #[arg(long = "capability", value_name = "CAP", value_delimiter = ',')]
        capabilities: Vec<String>,
        #[arg(long)]
        requires: Option<String>,
        #[arg(long)]
        ensures: Option<String>,
    },
    Match {
        expr: String,
        #[arg(long = "arm", value_name = "PATTERN=>BODY")]
        arms: Vec<String>,
        #[arg(long)]
        exhaustive: bool,
    },
    Test {
        #[arg(long = "for")]
        target: String,
        #[arg(long)]
        run_pass: bool,
        #[arg(long)]
        compile_fail: bool,
    },
}

#[derive(Debug, Clone, Subcommand)]
enum CheckpointSubcommand {
    Create {
        #[arg(long, default_value = ".")]
        project: PathBuf,
    },
    List {
        #[arg(long, default_value = ".")]
        project: PathBuf,
    },
    Restore {
        checkpoint: String,
        #[arg(long, default_value = ".")]
        project: PathBuf,
    },
    Diff {
        checkpoint: String,
        #[arg(long)]
        to: Option<String>,
        #[arg(long, default_value = ".")]
        project: PathBuf,
    },
}

#[derive(Debug, Clone, Subcommand)]
enum SessionSubcommand {
    Create {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long)]
        label: Option<String>,
        #[arg(long, value_name = "N")]
        now_ms: Option<u64>,
    },
    List {
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long, value_name = "N")]
        now_ms: Option<u64>,
    },
    Lock {
        #[command(subcommand)]
        command: SessionLockSubcommand,
    },
    Conflicts {
        plan: PathBuf,
        #[arg(long, default_value = ".")]
        project: PathBuf,
    },
    Merge {
        plan: PathBuf,
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long)]
        offline: bool,
        #[arg(long, value_name = "N")]
        now_ms: Option<u64>,
    },
}

#[derive(Debug, Clone, Subcommand)]
enum SessionLockSubcommand {
    Acquire {
        session: String,
        #[arg(long = "for", value_name = "TARGET", num_args = 1..)]
        target: Vec<String>,
        #[arg(long, default_value_t = session::default_lease_ms(), value_name = "N")]
        lease_ms: u64,
        #[arg(long)]
        operation_id: Option<String>,
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long, value_name = "N")]
        now_ms: Option<u64>,
    },
    Release {
        session: String,
        #[arg(long = "for", value_name = "TARGET", num_args = 1..)]
        target: Vec<String>,
        #[arg(long, default_value = ".")]
        project: PathBuf,
        #[arg(long, value_name = "N")]
        now_ms: Option<u64>,
    },
}

#[derive(Debug, Clone, Subcommand)]
enum CacheCommand {
    /// Remove all results of earlier builds
    Clear,
}

#[derive(Debug, Clone, Subcommand)]
enum PkgCommand {
    Publish {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long)]
        registry: Option<String>,
        #[arg(long)]
        registry_config: Option<PathBuf>,
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        json: bool,
    },
    Search {
        query: Option<String>,
        #[arg(long)]
        registry: Option<String>,
        #[arg(long)]
        registry_config: Option<PathBuf>,
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        json: bool,
    },
    Install {
        #[arg(required = true)]
        specs: Vec<String>,
        #[arg(long, default_value = ".")]
        path: PathBuf,
        #[arg(long)]
        registry: Option<String>,
        #[arg(long)]
        registry_config: Option<PathBuf>,
        #[arg(long)]
        token: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SandboxProfileArg {
    None,
    Ci,
    Strict,
}

impl TestModeArg {
    fn to_harness_mode(self) -> HarnessMode {
        match self {
            TestModeArg::All => HarnessMode::All,
            TestModeArg::RunPass => HarnessMode::RunPass,
            TestModeArg::CompileFail => HarnessMode::CompileFail,
            TestModeArg::Golden => HarnessMode::Golden,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            TestModeArg::All => "all",
            TestModeArg::RunPass => "run-pass",
            TestModeArg::CompileFail => "compile-fail",
            TestModeArg::Golden => "golden",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "all" => Some(TestModeArg::All),
            "run-pass" => Some(TestModeArg::RunPass),
            "compile-fail" => Some(TestModeArg::CompileFail),
            "golden" => Some(TestModeArg::Golden),
            _ => None,
        }
    }
}

impl TestgenStrategyArg {
    fn to_strategy(self) -> testgen::TestStrategy {
        match self {
            Self::Boundary => testgen::TestStrategy::Boundary,
            Self::InvariantViolation => testgen::TestStrategy::InvariantViolation,
            Self::ExhaustiveMatch => testgen::TestStrategy::ExhaustiveMatch,
            Self::EffectCoverage => testgen::TestStrategy::EffectCoverage,
            Self::Property => testgen::TestStrategy::Property,
        }
    }
}

impl SandboxProfileArg {
    fn to_profile(self) -> SandboxProfile {
        match self {
            SandboxProfileArg::None => SandboxProfile::None,
            SandboxProfileArg::Ci => SandboxProfile::Ci,
            SandboxProfileArg::Strict => SandboxProfile::Strict,
        }
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

fn main() {
    // The main thread's stack (1 MiB on Windows) is too small for the recursive front end and
    // code generator, so the CLI runs on a thread with the compiler's stack size.
    let result = match run_on_compiler_stack("aic-main", run_cli) {
        Ok(result) => result,
        Err(err) => Err(anyhow::anyhow!("failed to start compiler thread: {err}")),
    };
    let exit = match result {
        Ok(code) => code,
        Err(err) => match err.downcast_ref::<DiagnosticError>() {
            Some(DiagnosticError(diagnostic)) => {
                eprint!("{}", diagnostics_pretty(std::slice::from_ref(diagnostic)));
                EXIT_DIAGNOSTIC_ERROR
            }
            None => {
                eprintln!("internal error: {}", short_paths_in(&format!("{err:#}")));
                EXIT_INTERNAL_ERROR
            }
        },
    };
    std::process::exit(exit);
}

/// At most `max_errors` diagnostics. A line on the standard error says when some are left out.
fn diagnostics_to_show(diagnostics: Vec<Diagnostic>, max_errors: usize) -> Vec<Diagnostic> {
    let CappedDiagnostics { shown, total } = sort_and_cap_diagnostics(diagnostics, max_errors);
    if shown.len() < total {
        eprintln!(
            "check: {} of {total} messages; `--max-errors {total}` shows all",
            shown.len()
        );
    }
    shown
}

fn parse_max_errors(value: &str) -> Result<usize, String> {
    let parsed = value
        .parse::<usize>()
        .map_err(|_| format!("invalid value `{value}` for --max-errors"))?;
    if parsed == 0 {
        Err("--max-errors must be greater than 0".to_string())
    } else {
        Ok(parsed)
    }
}

fn parse_coverage_percent(value: &str) -> Result<f64, String> {
    let parsed = value
        .parse::<f64>()
        .map_err(|_| format!("invalid value `{value}` for --min"))?;
    if !parsed.is_finite() {
        return Err("--min must be a finite number".to_string());
    }
    if !(0.0..=100.0).contains(&parsed) {
        return Err("--min must be within [0, 100]".to_string());
    }
    Ok(parsed)
}

fn parse_positive_u32(value: &str) -> Result<u32, String> {
    let parsed = value
        .parse::<u32>()
        .map_err(|_| format!("invalid value `{value}`"))?;
    if parsed == 0 {
        Err("value must be greater than 0".to_string())
    } else {
        Ok(parsed)
    }
}

fn parse_positive_usize(value: &str) -> Result<usize, String> {
    let parsed = value
        .parse::<usize>()
        .map_err(|_| format!("invalid value `{value}`"))?;
    if parsed == 0 {
        Err("value must be greater than 0".to_string())
    } else {
        Ok(parsed)
    }
}

fn env_flag_enabled(name: &str) -> bool {
    let Ok(value) = std::env::var(name) else {
        return false;
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    !matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    )
}

fn grammar_contract_json() -> serde_json::Value {
    serde_json::json!({
        "version": GRAMMAR_VERSION,
        "format": GRAMMAR_FORMAT,
        "grammar": GRAMMAR_EBNF,
        "source_path": GRAMMAR_SOURCE_PATH,
        "source_contract_path": GRAMMAR_SOURCE_CONTRACT_PATH
    })
}

#[derive(Debug, Clone, Serialize)]
struct AstJsonResponse {
    version: &'static str,
    module: Option<String>,
    ast: aicore::ast::Program,
    ir: aicore::ir::Program,
    resolved_types: Vec<ResolvedTypeEntry>,
    generic_instantiations: Vec<aicore::ir::GenericInstantiation>,
    function_effects: BTreeMap<String, Vec<String>>,
    contracts: AstContracts,
    import_graph: AstImportGraph,
    diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, Serialize)]
struct ResolvedTypeEntry {
    id: u32,
    repr: String,
}

#[derive(Debug, Clone, Serialize)]
struct AstContracts {
    functions: Vec<AstFunctionContract>,
}

#[derive(Debug, Clone, Serialize)]
struct AstFunctionContract {
    item_index: usize,
    method_index: Option<usize>,
    module: Option<String>,
    function: String,
    function_span: aicore::span::Span,
    requires: Option<AstContractClause>,
    ensures: Option<AstContractClause>,
}

#[derive(Debug, Clone, Serialize)]
struct AstContractClause {
    span: aicore::span::Span,
    expr: aicore::ast::Expr,
}

#[derive(Debug, Clone, Serialize)]
struct AstImportGraph {
    entry_module: Option<String>,
    imports: Vec<String>,
    item_modules: Vec<Option<String>>,
    nodes: Vec<String>,
    edges: Vec<AstImportEdge>,
}

#[derive(Debug, Clone, Serialize)]
struct AstImportEdge {
    from: String,
    to: String,
}

#[derive(Debug, Clone, Serialize)]
struct CheckHolesResponse {
    holes: Vec<CheckHoleEntry>,
}

/// `aic check --report-shares --json`: the check response of the daemon with
/// the shares.
#[derive(Debug, Serialize)]
struct CheckSharesResponse {
    protocol_version: &'static str,
    phase: &'static str,
    input: String,
    ok: bool,
    cache_hit: bool,
    fingerprint: String,
    has_errors: bool,
    diagnostics: Vec<Diagnostic>,
    /// `None` when the program has errors.
    shares: Option<Vec<ShareEntry>>,
    duration_ms: u128,
}

/// `aic check --show-panics --json`: the check response of the daemon with what the runs
/// of the functions have shown.
#[derive(Debug, Serialize)]
struct CheckPanicsResponse {
    protocol_version: &'static str,
    phase: &'static str,
    input: String,
    ok: bool,
    cache_hit: bool,
    fingerprint: String,
    has_errors: bool,
    diagnostics: Vec<Diagnostic>,
    /// `None` when the program has errors that have nothing to do with a run.
    panics: Option<Vec<Trial>>,
    duration_ms: u128,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct CheckHoleEntry {
    line: usize,
    inferred: String,
    context: String,
}

fn build_ast_response(front: FrontendOutput) -> AstJsonResponse {
    let FrontendOutput {
        ast,
        ir,
        resolution,
        typecheck,
        diagnostics,
        item_modules,
        ..
    } = front;

    let module = ir.module.as_ref().map(|path| path.join("."));

    let mut resolved_types = ir
        .types
        .iter()
        .map(|ty| ResolvedTypeEntry {
            id: ty.id.0,
            repr: ty.repr.clone(),
        })
        .collect::<Vec<_>>();
    resolved_types.sort_by_key(|entry| entry.id);

    let aicore::typecheck::TypecheckOutput {
        function_effect_usage,
        mut generic_instantiations,
        ..
    } = typecheck;

    generic_instantiations.sort_by(|left, right| {
        left.id
            .cmp(&right.id)
            .then_with(|| left.name.cmp(&right.name))
            .then_with(|| left.mangled.cmp(&right.mangled))
    });

    let function_effects = function_effect_usage
        .into_iter()
        .map(|(function, effects)| (function, effects.into_iter().collect::<Vec<_>>()))
        .collect::<BTreeMap<_, _>>();

    let contracts = collect_contracts(&ast, &item_modules);
    let import_graph = collect_import_graph(&resolution, &item_modules);

    AstJsonResponse {
        version: AST_RESPONSE_VERSION,
        module,
        ast,
        ir,
        resolved_types,
        generic_instantiations,
        function_effects,
        contracts,
        import_graph,
        diagnostics,
    }
}

fn collect_contracts(
    ast: &aicore::ast::Program,
    item_modules: &[Option<Vec<String>>],
) -> AstContracts {
    let mut functions = Vec::new();
    for (item_index, item) in ast.items.iter().enumerate() {
        let module = item_modules
            .get(item_index)
            .and_then(|entry| entry.as_ref().map(|segments| segments.join(".")));
        match item {
            aicore::ast::Item::Function(function) => {
                push_function_contract(
                    &mut functions,
                    item_index,
                    None,
                    &module,
                    function.name.clone(),
                    function,
                );
            }
            aicore::ast::Item::Trait(trait_def) => {
                for (method_index, method) in trait_def.methods.iter().enumerate() {
                    push_function_contract(
                        &mut functions,
                        item_index,
                        Some(method_index),
                        &module,
                        format!("{}::{}", trait_def.name, method.name),
                        method,
                    );
                }
            }
            aicore::ast::Item::Impl(impl_def) => {
                for (method_index, method) in impl_def.methods.iter().enumerate() {
                    push_function_contract(
                        &mut functions,
                        item_index,
                        Some(method_index),
                        &module,
                        format!("{}::{}", impl_def.trait_name, method.name),
                        method,
                    );
                }
            }
            aicore::ast::Item::Struct(_)
            | aicore::ast::Item::Enum(_)
            | aicore::ast::Item::Effect(_) => {}
        }
    }
    AstContracts { functions }
}

fn push_function_contract(
    functions: &mut Vec<AstFunctionContract>,
    item_index: usize,
    method_index: Option<usize>,
    module: &Option<String>,
    function_name: String,
    function: &aicore::ast::Function,
) {
    if function.requires.is_none() && function.ensures.is_none() {
        return;
    }

    functions.push(AstFunctionContract {
        item_index,
        method_index,
        module: module.clone(),
        function: function_name,
        function_span: function.span,
        requires: function.requires.as_ref().map(|expr| AstContractClause {
            span: expr.span,
            expr: expr.clone(),
        }),
        ensures: function.ensures.as_ref().map(|expr| AstContractClause {
            span: expr.span,
            expr: expr.clone(),
        }),
    });
}

fn collect_import_graph(
    resolution: &aicore::resolver::Resolution,
    item_modules: &[Option<Vec<String>>],
) -> AstImportGraph {
    let entry_module = resolution.entry_module.clone();
    let imports = resolution.imports.iter().cloned().collect::<Vec<_>>();
    let item_modules = item_modules
        .iter()
        .map(|module| module.as_ref().map(|segments| segments.join(".")))
        .collect::<Vec<_>>();

    let edge_from = entry_module.clone().unwrap_or_else(|| "<root>".to_string());
    let edges = imports
        .iter()
        .map(|to| AstImportEdge {
            from: edge_from.clone(),
            to: to.clone(),
        })
        .collect::<Vec<_>>();

    let mut nodes = BTreeSet::new();
    nodes.insert(edge_from);
    for import in &imports {
        nodes.insert(import.clone());
    }
    for module in item_modules.iter().flatten() {
        nodes.insert(module.clone());
    }

    AstImportGraph {
        entry_module,
        imports,
        item_modules,
        nodes: nodes.into_iter().collect(),
        edges,
    }
}

fn print_symbol_query_report(report: &symbol_query::QueryReport) {
    print_symbol_index_warnings(
        report.files_scanned,
        report.files_indexed,
        report.files_skipped,
        &report.skipped_files,
    );

    if report.symbols.is_empty() {
        println!("query: no symbols matched");
        return;
    }

    println!(
        "query: matched {} of {} symbol(s)",
        report.matched_symbols, report.total_symbols
    );
    print_symbol_list(&report.symbols);
}

fn print_symbol_index_warnings(
    files_scanned: usize,
    files_indexed: usize,
    files_skipped: usize,
    warnings: &[symbol_query::SymbolIndexWarning],
) {
    if warnings.is_empty() {
        return;
    }

    println!(
        "index: scanned {files_scanned} file(s), indexed {files_indexed}, skipped {files_skipped}"
    );
    println!("index warnings:");
    for warning in warnings {
        println!("  - {}: {}", warning.file, warning.summary);
        if !warning.codes.is_empty() {
            println!("    codes: {}", warning.codes.join(", "));
        }
    }
}

fn eprint_symbol_index_warnings(
    files_scanned: usize,
    files_indexed: usize,
    files_skipped: usize,
    warnings: &[symbol_query::SymbolIndexWarning],
) {
    if warnings.is_empty() {
        return;
    }

    eprintln!(
        "index: scanned {files_scanned} file(s), indexed {files_indexed}, skipped {files_skipped}"
    );
    eprintln!("index warnings:");
    for warning in warnings {
        eprintln!("  - {}: {}", warning.file, warning.summary);
        if !warning.codes.is_empty() {
            eprintln!("    codes: {}", warning.codes.join(", "));
        }
    }
}

fn print_symbol_list(symbols: &[symbol_query::SymbolRecord]) {
    if symbols.is_empty() {
        println!("symbols: no symbols found");
        return;
    }

    for symbol in symbols {
        println!(
            "{} {}:{}:{} {}",
            symbol.kind.as_str(),
            symbol.location.file,
            symbol.location.line,
            symbol.location.column,
            symbol.signature
        );

        if let Some(module) = &symbol.module {
            println!("  module: {module}");
        }
        if let Some(container) = &symbol.container {
            println!("  container: {container}");
        }
        if !symbol.effects.is_empty() {
            println!("  effects: {}", symbol.effects.join(", "));
        }
        if !symbol.capabilities.is_empty() {
            println!("  capabilities: {}", symbol.capabilities.join(", "));
        }
        for param in symbol.parameters.iter().flatten() {
            println!("  parameter {} {}", param.name, param.describe());
        }
        if let Some(requires) = &symbol.requires {
            println!("  requires: {requires}");
        }
        if let Some(ensures) = &symbol.ensures {
            println!("  ensures: {ensures}");
        }
        if let Some(invariant) = &symbol.invariant {
            println!("  invariant: {invariant}");
        }
        for line in symbol.ownership.iter().flat_map(evidence::lines) {
            println!("  costs: {line}");
        }
    }
}

/// The file or the folder of a command that does not show the diagnostics of a program.
/// The other commands report a missing one with these.
fn input_of(command: &Command) -> Option<&Path> {
    match command {
        Command::Metrics { input, .. }
        | Command::SuggestContracts { input, .. }
        | Command::SuggestEffects { input, .. }
        | Command::IrMigrate { input }
        | Command::VerifyIntrinsics { input, .. } => Some(input),
        Command::ValidateCall { project, .. }
        | Command::ValidateType { project, .. }
        | Command::Suggest { project, .. }
        | Command::Query { project, .. }
        | Command::Symbols { project, .. }
        | Command::Synthesize { project, .. }
        | Command::Testgen { project, .. } => Some(project),
        Command::Migrate { path, .. } | Command::Lock { path, .. } => Some(path),
        // `--replay` names the tests.
        Command::Test { path, replay, .. } => replay.is_none().then_some(path),
        _ => None,
    }
}

/// Runs a command that only writes a form of `port_forms`, always with relative paths.
fn print_form(
    write: impl FnOnce(BufWriter<StdoutLock>) -> anyhow::Result<bool>,
) -> anyhow::Result<i32> {
    show_relative_paths();
    Ok(match write(BufWriter::new(std::io::stdout().lock()))? {
        true => EXIT_OK,
        false => EXIT_DIAGNOSTIC_ERROR,
    })
}

fn run_cli() -> anyhow::Result<i32> {
    let cli = Cli::parse();
    if cli.relative_paths {
        show_relative_paths();
    }
    if let Some(input) = input_of(&cli.command) {
        check_input(input)?;
    }

    let exit = match cli.command {
        Command::Init { path } => {
            let project = match init_project(&path)? {
                InitResult::Created(project) => project,
                InitResult::Exists(files) => {
                    eprintln!(
                        "init: {} already has `{}`; nothing is changed",
                        path.display(),
                        files.join("` and `")
                    );
                    eprintln!(
                        "help: use another folder, or delete what is there for a new project"
                    );
                    return Ok(EXIT_DIAGNOSTIC_ERROR);
                }
            };
            println!("initialized AICore project at {}", path.display());
            if let Some(directory) = project.changed_from {
                println!(
                    "the package is `{}`, because `{directory}` is not a valid name for a module",
                    project.package
                );
            }
            EXIT_OK
        }
        Command::Setup { std_root } => {
            let installed = install_std(std_root.as_deref())?;
            println!(
                "installed AICore standard library at {}",
                installed.display()
            );
            EXIT_OK
        }
        Command::Cache { command } => {
            match BuildCache::of_user() {
                None => println!("the build cache is off"),
                Some(cache) => {
                    let (contents, end) = match command {
                        None => (
                            cache.contents(),
                            format!(", limit {}", megabytes(cache.limit())),
                        ),
                        Some(CacheCommand::Clear) => {
                            let removed = cache.clear().map_err(|error| {
                                let folder = cache.folder().display();
                                anyhow::anyhow!("failed to remove {folder}: {error}")
                            })?;
                            (removed, " removed".to_string())
                        }
                    };
                    println!(
                        "{}: {} objects, {}{end}",
                        cache.folder().display(),
                        contents.objects,
                        megabytes(contents.bytes)
                    );
                }
            }
            EXIT_OK
        }
        Command::Check {
            input,
            json,
            sarif,
            show_holes,
            report_shares,
            show_panics,
            report_ownership,
            function,
            profile,
            show_checks,
            trust,
            solver,
            offline,
            warn_unused,
            max_errors,
        } => {
            let started = Instant::now();
            let root = match input.is_dir() {
                true => input.clone(),
                false => find_project_root(&input),
            };
            let request = report_ownership.map(|form| ownership_report::Request {
                form: match form {
                    ReportForm::Short => ownership_report::Form::Short,
                    ReportForm::Full => ownership_report::Form::Full,
                },
                function: function.as_deref(),
                profile: match profile {
                    None | Some(ReportProfile::Program) => Profile::Program,
                    Some(ReportProfile::Library) => Profile::Library,
                },
                declared_at: None,
                root: &root,
                sources: &ON_DISK,
            });
            let options = CheckOptions {
                offline,
                show_holes,
                warn_unused,
                report_shares,
                report_ownership: request.as_ref(),
                show_checks: show_checks.map(|_| root.as_path()),
                trust: trust.then_some(root.as_path()),
                solver,
            };
            let CheckData {
                diagnostics,
                holes,
                shares,
                costs,
                checks,
                trusts,
                trials,
            } = collect_check_data(&input, options)?;
            let has_any_errors = has_errors(&diagnostics);
            if trust {
                let programs = (!has_any_errors).then_some(trusts);
                let diagnostics = diagnostics_to_show(diagnostics, max_errors);
                let report = trust::Report::new(programs, diagnostics, &root);
                if json {
                    println!("{}", report.to_json()?);
                } else {
                    print!("{}", diagnostics_pretty(&report.diagnostics));
                    print!("{}", trust::render(&report));
                }
                return Ok(if report.ok {
                    EXIT_OK
                } else {
                    EXIT_DIAGNOSTIC_ERROR
                });
            }
            if let Some(form) = show_checks {
                let form = match form {
                    ChecksForm::Open => checks::Form::Open,
                    ChecksForm::All => checks::Form::All,
                };
                let programs = (!has_any_errors).then_some(checks);
                let diagnostics = diagnostics_to_show(diagnostics, max_errors);
                if !json {
                    print!("{}", diagnostics_pretty(&diagnostics));
                }
                let report = checks::Report::new(form, programs, diagnostics);
                if json {
                    println!("{}", report.to_json()?);
                } else {
                    print!("{}", checks::render(&report));
                }
                return Ok(if report.ok {
                    EXIT_OK
                } else {
                    EXIT_DIAGNOSTIC_ERROR
                });
            }
            if let Some(request) = &request {
                let costs = (!has_any_errors).then_some(costs);
                let diagnostics = diagnostics_to_show(diagnostics, max_errors);
                if !json {
                    print!("{}", diagnostics_pretty(&diagnostics));
                }
                let report = ownership_report::Report::new(request, costs, diagnostics);
                if json {
                    println!("{}", ownership_report::to_json(&report)?);
                } else {
                    print!("{}", ownership_report::render(&report));
                }
                return Ok(if report.ok {
                    EXIT_OK
                } else {
                    EXIT_DIAGNOSTIC_ERROR
                });
            }
            if report_shares && json {
                let response = CheckSharesResponse {
                    protocol_version: DAEMON_PROTOCOL_VERSION,
                    phase: "check",
                    input: canonical_machine_path(&input),
                    ok: !has_any_errors,
                    cache_hit: false,
                    fingerprint: fingerprint_of(&input, offline, has_any_errors)?,
                    has_errors: has_any_errors,
                    diagnostics: diagnostics_to_show(diagnostics, max_errors),
                    shares: shares.filter(|_| !has_any_errors),
                    duration_ms: started.elapsed().as_millis(),
                };
                println!("{}", serde_json::to_string_pretty(&response)?);
            } else if show_panics && json {
                let response = CheckPanicsResponse {
                    protocol_version: DAEMON_PROTOCOL_VERSION,
                    phase: "check",
                    input: canonical_machine_path(&input),
                    ok: !has_any_errors,
                    cache_hit: false,
                    fingerprint: fingerprint_of(&input, offline, has_any_errors)?,
                    has_errors: has_any_errors,
                    diagnostics: diagnostics_to_show(diagnostics, max_errors),
                    panics: trials,
                    duration_ms: started.elapsed().as_millis(),
                };
                println!("{}", serde_json::to_string_pretty(&response)?);
            } else if show_holes {
                let response = typed_holes_response(holes);
                println!("{}", serde_json::to_string_pretty(&response)?);
            } else {
                let diagnostics = diagnostics_to_show(diagnostics, max_errors);
                if sarif {
                    let sarif =
                        diagnostics_to_sarif(&diagnostics, "aic", env!("CARGO_PKG_VERSION"));
                    println!("{}", serde_json::to_string_pretty(&sarif)?);
                } else if json {
                    println!("{}", serde_json::to_string_pretty(&diagnostics)?);
                } else if diagnostics.is_empty() {
                    println!("check: ok");
                } else {
                    print!("{}", diagnostics_pretty(&diagnostics));
                }
                if report_shares && has_any_errors {
                    println!("shares: not computed, because the program has errors");
                } else if let Some(shares) = shares {
                    print!("{}", render_share_report(&shares));
                }
                if show_panics {
                    match trials {
                        Some(trials) => print!("{}", aicore::contracts::trial::render(&trials)),
                        None => println!("panics: not computed, because the program has errors"),
                    }
                }
            }

            if has_any_errors {
                EXIT_DIAGNOSTIC_ERROR
            } else {
                EXIT_OK
            }
        }
        Command::Ast {
            input,
            json,
            offline,
        } => {
            if !json {
                anyhow::bail!("`aic ast` requires --json");
            }
            let front = run_frontend_with_options(&input, FrontendOptions { offline })?;
            let has_any_errors = has_errors(&front.diagnostics);
            let response = build_ast_response(front);
            let response = shown_string(aicore::json_text::to_indented(&response)?);
            println!("{response}");
            if has_any_errors {
                EXIT_DIAGNOSTIC_ERROR
            } else {
                EXIT_OK
            }
        }
        Command::Impact {
            function,
            input,
            offline,
        } => {
            let front = run_frontend_with_options(&input, FrontendOptions { offline })?;
            if has_errors(&front.diagnostics) {
                print!("{}", diagnostics_pretty(&front.diagnostics));
                EXIT_DIAGNOSTIC_ERROR
            } else {
                let options = FrontendOptions { offline };
                match aicore::impact::analyze(&input, options, &front, &function) {
                    Ok(report) => {
                        println!("{}", serde_json::to_string_pretty(&report)?);
                        EXIT_OK
                    }
                    Err(err) => {
                        eprintln!("impact: {err}");
                        EXIT_DIAGNOSTIC_ERROR
                    }
                }
            }
        }
        Command::SuggestEffects { input, offline } => {
            let front = run_frontend_with_options(&input, FrontendOptions { offline })?;
            if let Some(error) = front.package_error() {
                return Err(error.into());
            }
            let has_any_errors = has_errors(&front.diagnostics);
            let report = aicore::suggest_effects::analyze(&front);
            println!("{}", serde_json::to_string_pretty(&report)?);
            if has_any_errors {
                EXIT_DIAGNOSTIC_ERROR
            } else {
                EXIT_OK
            }
        }
        Command::SuggestContracts {
            input,
            json,
            offline,
        } => {
            let options = FrontendOptions { offline };
            let front = run_frontend_with_options(&input, options)?;
            if let Some(error) = front.package_error() {
                return Err(error.into());
            }
            let has_any_errors = has_errors(&front.diagnostics);
            let report = match has_any_errors {
                true => SuggestContractsResponse::default(),
                false => suggest_contracts::analyze(&front, options)?,
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else if has_any_errors {
                println!("suggest-contracts: not computed, because the program has errors");
            } else {
                println!("{}", suggest_contracts::format_text(&report));
            }
            if has_any_errors {
                EXIT_DIAGNOSTIC_ERROR
            } else {
                EXIT_OK
            }
        }
        Command::ValidateCall {
            target,
            arg_types,
            project,
            offline,
        } => {
            let project_root = resolve_project_root(&project);
            let response =
                api_conformance::validate_call(&project_root, &target, &arg_types, offline)?;
            println!("{}", serde_json::to_string_pretty(&response)?);
            if response.ok {
                EXIT_OK
            } else {
                EXIT_DIAGNOSTIC_ERROR
            }
        }
        Command::ValidateType {
            type_expr,
            project,
            offline,
        } => {
            let project_root = resolve_project_root(&project);
            let response = api_conformance::validate_type(&project_root, &type_expr, offline)?;
            println!("{}", serde_json::to_string_pretty(&response)?);
            if response.ok {
                EXIT_OK
            } else {
                EXIT_DIAGNOSTIC_ERROR
            }
        }
        Command::Suggest {
            partial,
            project,
            limit,
        } => {
            let project_root = resolve_project_root(&project);
            let response = api_conformance::suggest_partial(&project_root, &partial, Some(limit))?;
            println!("{}", serde_json::to_string_pretty(&response)?);
            EXIT_OK
        }
        Command::Context {
            target,
            depth,
            limit,
            cursor,
            project,
            protocol,
            ownership,
            json,
        } => {
            let query = context_query::ContextQuery {
                project: &project,
                target: &target,
                depth,
                limit,
                cursor: cursor.as_ref(),
                ownership,
            };
            let report = match context_query::build_context_report(query) {
                Ok(report) => report,
                Err(err) => {
                    eprintln!("context: {err:#}");
                    return Ok(EXIT_DIAGNOSTIC_ERROR);
                }
            };
            if json {
                // Only a client that knows the pages has a cursor or asks for the ownership.
                let has_pages =
                    protocol != CLI_JSON_PROTOCOL_DEFAULT_VERSION || cursor.is_some() || ownership;
                let report = match has_pages {
                    true => report,
                    false => report.without_pages(),
                };
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("{}", context_query::format_context_report_text(&report));
            }
            EXIT_OK
        }
        Command::Query {
            project,
            kind,
            name,
            module,
            effects,
            has_contract,
            has_invariant,
            generic_over,
            has_requires,
            has_ensures,
            limit,
            strict_index,
            ownership,
            json,
        } => {
            let filters = symbol_query::QueryFilters {
                kind: kind.map(QueryKindArg::to_symbol_kind),
                name_pattern: name,
                module_pattern: module,
                effects,
                has_contract,
                has_invariant,
                generic_over,
                has_requires,
                has_ensures,
                limit,
            };
            let options = symbol_query::QueryOptions {
                strict_index,
                ownership,
            };
            if json {
                let response =
                    symbol_query::build_query_response_with_options(&project, filters, options)?;
                println!("{}", serde_json::to_string_pretty(&response)?);
                if response.ok {
                    EXIT_OK
                } else {
                    response
                        .error
                        .as_ref()
                        .map(|error| {
                            if error.is_usage_error() {
                                EXIT_USAGE_ERROR
                            } else {
                                EXIT_DIAGNOSTIC_ERROR
                            }
                        })
                        .unwrap_or(EXIT_DIAGNOSTIC_ERROR)
                }
            } else {
                let report =
                    match symbol_query::query_symbols_with_options(&project, filters, options) {
                        Ok(report) => report,
                        Err(err) => {
                            eprintln!("{err}");
                            return Ok(if err.is_usage_error() {
                                EXIT_USAGE_ERROR
                            } else {
                                EXIT_DIAGNOSTIC_ERROR
                            });
                        }
                    };
                if strict_index && report.files_skipped > 0 {
                    eprintln!(
                        "query: strict index mode failed because {} file(s) were skipped",
                        report.files_skipped
                    );
                    eprint_symbol_index_warnings(
                        report.files_scanned,
                        report.files_indexed,
                        report.files_skipped,
                        &report.skipped_files,
                    );
                    return Ok(EXIT_DIAGNOSTIC_ERROR);
                }
                print_symbol_query_report(&report);
                EXIT_OK
            }
        }
        Command::Symbols {
            project,
            format,
            strict_index,
            json,
        } => {
            let response =
                symbol_query::build_symbols_response_with_options(&project, strict_index)?;
            if json || matches!(format, SymbolsFormatArg::Json) {
                println!("{}", serde_json::to_string_pretty(&response)?);
            } else {
                print_symbol_index_warnings(
                    response.files_scanned,
                    response.files_indexed,
                    response.files_skipped,
                    &response.skipped_files,
                );
                print_symbol_list(&response.symbols);
            }
            if response.ok {
                EXIT_OK
            } else {
                EXIT_DIAGNOSTIC_ERROR
            }
        }
        Command::Scaffold { command, json } => {
            let scaffold = match (|| -> anyhow::Result<scaffold::ScaffoldOutput> {
                Ok(match command {
                    ScaffoldSubcommand::Struct {
                        name,
                        fields,
                        with_invariant,
                        inline_fields,
                    } => {
                        let mut field_specs = fields;
                        field_specs.extend(scaffold::parse_inline_items(&inline_fields)?);
                        let parsed_fields = scaffold::parse_struct_fields(&field_specs)?;
                        scaffold::scaffold_struct(&name, &parsed_fields, with_invariant.as_deref())
                    }
                    ScaffoldSubcommand::Enum {
                        name,
                        variants,
                        inline_variants,
                    } => {
                        let mut variant_specs = variants;
                        variant_specs.extend(scaffold::parse_inline_items(&inline_variants)?);
                        let parsed_variants = scaffold::parse_enum_variants(&variant_specs)?;
                        scaffold::scaffold_enum(&name, &parsed_variants)
                    }
                    ScaffoldSubcommand::Fn {
                        name,
                        params,
                        return_type,
                        effects,
                        capabilities,
                        requires,
                        ensures,
                    } => {
                        let parsed_params = scaffold::parse_params(&params)?;
                        scaffold::scaffold_function(&scaffold::FnScaffoldOptions {
                            name,
                            params: parsed_params,
                            return_type,
                            effects,
                            capabilities,
                            requires,
                            ensures,
                        })?
                    }
                    ScaffoldSubcommand::Match {
                        expr,
                        arms,
                        exhaustive,
                    } => {
                        let parsed_arms = scaffold::parse_match_arms(&arms)?;
                        scaffold::scaffold_match(&expr, parsed_arms, exhaustive)?
                    }
                    ScaffoldSubcommand::Test {
                        target,
                        run_pass,
                        compile_fail,
                    } => {
                        let include_run_pass = run_pass || !compile_fail;
                        let include_compile_fail = compile_fail || !run_pass;
                        scaffold::scaffold_test(&scaffold::TestScaffoldOptions {
                            target_function: target,
                            include_run_pass,
                            include_compile_fail,
                        })
                    }
                })
            })() {
                Ok(scaffold) => scaffold,
                Err(err) => {
                    eprintln!("scaffold: {err}");
                    return Ok(EXIT_USAGE_ERROR);
                }
            };

            if json {
                println!("{}", serde_json::to_string_pretty(&scaffold)?);
            } else {
                println!("{}", scaffold.content);
            }

            EXIT_OK
        }
        Command::Synthesize {
            from,
            target,
            project,
            emit_dir,
            json,
        } => {
            let project_root = resolve_project_root(&project);
            let response = match from {
                SynthesizeFromArg::Spec => {
                    synthesize::synthesize_from_spec(&project_root, &target, emit_dir.as_deref())
                }
            };
            let response = match response {
                Ok(response) => response,
                Err(err) => {
                    eprintln!("synthesize: {err}");
                    return Ok(EXIT_DIAGNOSTIC_ERROR);
                }
            };

            if json {
                println!("{}", serde_json::to_string_pretty(&response)?);
            } else {
                println!("{}", synthesize::format_text(&response));
            }

            EXIT_OK
        }
        Command::Patch {
            preview: _,
            apply,
            project,
            patch,
            protocol,
            json,
        } => {
            let project_root = resolve_project_root(&project);
            let mode = if apply {
                PatchMode::Apply
            } else {
                PatchMode::Preview
            };
            let is_guarded = protocol != CLI_JSON_PROTOCOL_DEFAULT_VERSION;
            let response = patch_protocol::run_patch(&project_root, &patch, mode, is_guarded)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&response)?);
            } else {
                println!("{}", patch_protocol::format_patch_response_text(&response));
            }

            if response.ok {
                EXIT_OK
            } else {
                EXIT_DIAGNOSTIC_ERROR
            }
        }
        Command::Coverage {
            input,
            check,
            min,
            report,
            offline,
            timeout,
        } => {
            let seed = resolve_test_seed(None);
            let report_result = coverage::build_report(&input, seed, offline, timeout);
            let mut coverage_report = match report_result {
                Ok(coverage_report) => coverage_report,
                Err(err) => {
                    eprintln!("coverage: {err}");
                    return Ok(EXIT_DIAGNOSTIC_ERROR);
                }
            };
            if check {
                coverage::apply_threshold(&mut coverage_report, min);
            }
            if let Some(report_path) = report {
                coverage::write_report(&report_path, &coverage_report)?;
            }
            println!("{}", serde_json::to_string_pretty(&coverage_report)?);
            let reaches_minimum = coverage_report.check.is_none_or(|check| check.passed);
            if reaches_minimum && coverage_report.tests.failed.is_empty() {
                EXIT_OK
            } else {
                EXIT_DIAGNOSTIC_ERROR
            }
        }
        Command::Metrics {
            input,
            check,
            max_cyclomatic,
        } => {
            let mut metrics_report = metrics::build_report(&input)?;
            if check {
                let configured_thresholds = metrics_thresholds_for_input(&input)?;
                let thresholds = metrics::resolve_thresholds(
                    configured_thresholds,
                    MetricsThresholdOverrides {
                        max_cyclomatic,
                        ..MetricsThresholdOverrides::default()
                    },
                );
                metrics::apply_thresholds(&mut metrics_report, thresholds);
            }
            println!("{}", serde_json::to_string_pretty(&metrics_report)?);
            if metrics_report
                .check
                .as_ref()
                .map(|result| result.passed)
                .unwrap_or(true)
            {
                EXIT_OK
            } else {
                EXIT_DIAGNOSTIC_ERROR
            }
        }
        Command::Bench {
            budget,
            output,
            compare,
        } => {
            let root = std::env::current_dir()?;
            let budget_spec = load_budget(&budget)?;
            let baseline = match compare.as_deref() {
                Some(path) => Some(load_compare_baseline(path)?),
                None => None,
            };
            let report = run_perf_gate(&root, &budget_spec, baseline.as_ref())?;
            let target = host_target_label();
            let trend = build_trend_report(&report, target);
            let ok = report.violations.is_empty();

            let payload = serde_json::json!({
                "phase": "bench",
                "schema_version": "1.0",
                "target": target,
                "ok": ok,
                "budget_path": budget.display().to_string(),
                "output_path": output.display().to_string(),
                "compare_path": compare.as_ref().map(|path| path.display().to_string()),
                "report": report,
                "trend": trend,
            });

            if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
            }
            let json = serde_json::to_string_pretty(&payload)?;
            std::fs::write(&output, &json)?;
            println!("{json}");

            if ok {
                EXIT_OK
            } else {
                EXIT_DIAGNOSTIC_ERROR
            }
        }
        Command::Diag {
            command,
            input,
            json,
            sarif,
            offline,
            warn_unused: diag_warn_unused,
        } => match command {
            Some(DiagSubcommand::ApplyFixes {
                input,
                dry_run,
                json,
                offline,
                warn_unused: apply_warn_unused,
            }) => {
                let diagnostics =
                    collect_diagnostics(&input, offline, diag_warn_unused || apply_warn_unused)?;

                let response = apply_safe_fixes(&diagnostics, dry_run)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&response)?);
                } else {
                    println!(
                        "diag apply-fixes (mode={}): {} applied, {} skipped, {} conflicts",
                        response.mode,
                        response.applied_count,
                        response.skipped_count,
                        response.conflicts.len()
                    );
                    for edit in &response.applied_edits {
                        println!(
                            "  apply {}:{}..{} {}",
                            edit.file, edit.start, edit.end, edit.message
                        );
                    }
                    for conflict in &response.conflicts {
                        eprintln!(
                            "  conflict {}:{}..{} {}",
                            conflict.file, conflict.start, conflict.end, conflict.message
                        );
                    }
                    for skip in &response.skipped {
                        eprintln!("  skip {} ({}): {}", skip.code, skip.reason, skip.message);
                    }
                }
                if response.ok {
                    EXIT_OK
                } else {
                    EXIT_DIAGNOSTIC_ERROR
                }
            }
            None => {
                let diagnostics = collect_diagnostics(&input, offline, diag_warn_unused)?;

                if sarif {
                    let sarif =
                        diagnostics_to_sarif(&diagnostics, "aic", env!("CARGO_PKG_VERSION"));
                    println!("{}", serde_json::to_string_pretty(&sarif)?);
                } else if json {
                    println!("{}", serde_json::to_string_pretty(&diagnostics)?);
                } else if diagnostics.is_empty() {
                    println!("check: ok");
                } else {
                    print!("{}", diagnostics_pretty(&diagnostics));
                }

                if has_errors(&diagnostics) {
                    EXIT_DIAGNOSTIC_ERROR
                } else {
                    EXIT_OK
                }
            }
        },
        Command::Explain { code, json } => {
            let entry = explain(&code);
            if json {
                println!("{}", serde_json::to_string_pretty(&entry)?);
            } else {
                print!("{}", explain_text(&entry));
            }
            if entry.known {
                EXIT_OK
            } else {
                EXIT_DIAGNOSTIC_ERROR
            }
        }
        Command::Fmt { input, check } => {
            let mut code = EXIT_OK;
            for (file, outcome) in format_path(&input, check) {
                let shown = file.display();
                let code_of_file = match outcome {
                    Outcome::Changed if check => {
                        eprintln!("format check failed: {shown}");
                        EXIT_DIAGNOSTIC_ERROR
                    }
                    Outcome::Formatted | Outcome::Changed => EXIT_OK,
                    Outcome::Diagnostics(diagnostics) => {
                        print!("{}", diagnostics_pretty(&diagnostics));
                        EXIT_DIAGNOSTIC_ERROR
                    }
                    Outcome::Unusable(error) => {
                        eprintln!("cannot format {shown}: {error}");
                        EXIT_USAGE_ERROR
                    }
                    Outcome::NotVerified(error) => {
                        eprintln!("{}", not_verified_message(&file, &error));
                        EXIT_INTERNAL_ERROR
                    }
                };
                code = code.max(code_of_file);
            }
            code
        }
        Command::Tokens(FormArgs { input }) => {
            print_form(|out| port_forms::write_tokens(&input, out))?
        }
        Command::Syntax(FormArgs { input }) => {
            print_form(|out| port_forms::write_syntax(&input, out))?
        }
        Command::Names(FormArgs { input }) => {
            print_form(|out| port_forms::write_names(&input, FrontendOptions::default(), out))?
        }
        Command::Ir {
            input,
            emit,
            offline,
        } => {
            let front = run_frontend_with_options(&input, FrontendOptions { offline })?;
            if has_errors(&front.diagnostics) {
                print!("{}", diagnostics_pretty(&front.diagnostics));
                EXIT_DIAGNOSTIC_ERROR
            } else {
                match emit {
                    EmitKind::Json => {
                        println!(
                            "{}",
                            shown_string(aicore::json_text::to_indented(&front.ir)?)
                        )
                    }
                    EmitKind::Text => println!("{}", shown_string(format_program(&front.ir))),
                }
                EXIT_OK
            }
        }
        Command::IrMigrate { input } => {
            let raw = std::fs::read_to_string(&input)?;
            let migrated = migrate_json_to_current(&raw)?;
            println!("{}", serde_json::to_string_pretty(&migrated)?);
            EXIT_OK
        }
        Command::Migrate {
            path,
            dry_run,
            json,
            report,
        } => {
            let migration = run_migration(&path, dry_run)?;
            if let Some(report_path) = report {
                write_migration_report(&report_path, &migration)?;
                if !json {
                    println!("wrote migration report {}", report_path.display());
                }
            }

            if json {
                println!("{}", serde_json::to_string_pretty(&migration)?);
            } else {
                println!(
                    "migration: scanned={} changed={} edits={} high-risk={} dry-run={}",
                    migration.files_scanned,
                    migration.files_changed,
                    migration.edits_planned,
                    migration.high_risk_edits,
                    migration.dry_run
                );
                for file in migration.files.iter().filter(|file| file.changed) {
                    let highest = file
                        .highest_risk
                        .as_deref()
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "none".to_string());
                    println!(
                        "  {} [{}] edits={} highest-risk={}",
                        file.path,
                        file.file_kind,
                        file.edits.len(),
                        highest
                    );
                    for edit in &file.edits {
                        println!(
                            "    {} {}:{} {}",
                            edit.rule, edit.start_line, edit.start_col, edit.description
                        );
                    }
                }
                if !migration.warnings.is_empty() {
                    println!("warnings:");
                    for warning in &migration.warnings {
                        println!("  - {}", warning);
                    }
                }
                if migration.high_risk_edits > 0 {
                    println!("note: high-risk migrations detected; review report before release.");
                }
            }
            EXIT_OK
        }
        Command::Lock { path, offline } => {
            // A workspace root needs no `aic.toml` of its own; do not move on
            // to a project around the workspace.
            let root = if workspace_manifest_path(&path).exists() {
                path
            } else {
                resolve_project_root(&path)
            };
            let options = PackageOptions { offline };
            let lock_path = generate_and_write_lockfile_with(&root, options)?;
            println!("generated {}", lock_path.display());
            EXIT_OK
        }
        Command::Pkg { command } => match command {
            PkgCommand::Publish {
                path,
                registry,
                registry_config,
                token,
                json,
            } => {
                let root = resolve_project_root(&path);
                let options = RegistryClientOptions {
                    registry,
                    registry_config,
                    token,
                };
                match pkg_publish_with_options(&root, &options) {
                    Ok(result) => {
                        if json {
                            println!("{}", serde_json::to_string_pretty(&result)?);
                        } else {
                            println!(
                                "published {}@{} ({})",
                                result.package, result.version, result.checksum
                            );
                            println!("registry path: {}", result.registry_path);
                        }
                        EXIT_OK
                    }
                    Err(diag) => {
                        if json {
                            println!("{}", serde_json::to_string_pretty(&vec![diag])?);
                        } else {
                            print!("{}", diagnostics_pretty(&[diag]));
                        }
                        EXIT_DIAGNOSTIC_ERROR
                    }
                }
            }
            PkgCommand::Search {
                query,
                registry,
                registry_config,
                token,
                json,
            } => {
                let root = resolve_project_root(Path::new("."));
                let options = RegistryClientOptions {
                    registry,
                    registry_config,
                    token,
                };
                match pkg_search_with_options(&root, query.as_deref(), &options) {
                    Ok(results) => {
                        if json {
                            println!("{}", serde_json::to_string_pretty(&results)?);
                        } else if results.is_empty() {
                            println!("no packages found");
                        } else {
                            for result in results {
                                println!(
                                    "{} latest={} versions={}",
                                    result.package,
                                    result.latest,
                                    result.versions.join(",")
                                );
                            }
                        }
                        EXIT_OK
                    }
                    Err(diag) => {
                        if json {
                            println!("{}", serde_json::to_string_pretty(&vec![diag])?);
                        } else {
                            print!("{}", diagnostics_pretty(&[diag]));
                        }
                        EXIT_DIAGNOSTIC_ERROR
                    }
                }
            }
            PkgCommand::Install {
                specs,
                path,
                registry,
                registry_config,
                token,
                json,
            } => {
                let root = resolve_project_root(&path);
                let options = RegistryClientOptions {
                    registry,
                    registry_config,
                    token,
                };
                match pkg_install_with_options(&root, &specs, &options) {
                    Ok(result) => {
                        if json {
                            println!("{}", serde_json::to_string_pretty(&result)?);
                        } else {
                            for item in &result.installed {
                                println!(
                                    "installed {}@{} ({}) -> {}",
                                    item.package, item.version, item.requirement, item.path
                                );
                            }
                            for record in &result.audit {
                                println!(
                                    "trust {}@{} {}: {}",
                                    record.package, record.version, record.decision, record.reason
                                );
                            }
                            println!("updated lockfile {}", result.lockfile);
                        }
                        EXIT_OK
                    }
                    Err(diag) => {
                        if json {
                            println!("{}", serde_json::to_string_pretty(&vec![diag])?);
                        } else {
                            print!("{}", diagnostics_pretty(&[diag]));
                        }
                        EXIT_DIAGNOSTIC_ERROR
                    }
                }
            }
        },
        Command::Build {
            input,
            output,
            artifact,
            target,
            static_link,
            debug_info,
            all_functions,
            level,
            offline,
            verify_hash,
            manifest,
            count_memory,
            system_allocator,
            emit_llvm,
            compiler_mode,
        } => {
            let allow_controlled_default = !all_functions
                && !emit_llvm
                && !count_memory
                && !system_allocator
                && build_request_supports_controlled_selfhost_default(
                    &input,
                    artifact,
                    target,
                    static_link,
                    debug_info,
                    level,
                    offline,
                    &verify_hash,
                    &manifest,
                );
            let effective_compiler_mode =
                match resolve_build_compiler_mode(compiler_mode, allow_controlled_default) {
                    Ok(mode) => mode,
                    Err(message) => {
                        eprintln!("{message}");
                        return Ok(EXIT_USAGE_ERROR);
                    }
                };
            if build_mode_uses_selfhost(effective_compiler_mode) {
                if all_functions {
                    eprintln!("self-host compiler build mode does not support --all-functions");
                    return Ok(EXIT_USAGE_ERROR);
                }
                if emit_llvm {
                    eprintln!("--emit-llvm needs --compiler-mode reference");
                    return Ok(EXIT_USAGE_ERROR);
                }
                if count_memory {
                    eprintln!("--count-memory needs --compiler-mode reference");
                    return Ok(EXIT_USAGE_ERROR);
                }
                if system_allocator {
                    eprintln!("--system-allocator needs --compiler-mode reference");
                    return Ok(EXIT_USAGE_ERROR);
                }
                return run_selfhost_build(
                    effective_compiler_mode,
                    input,
                    output,
                    artifact,
                    target,
                    static_link,
                    debug_info,
                    level,
                    offline,
                    verify_hash,
                    manifest,
                );
            }

            let resolved_target = target.or_else(host_build_target);
            let target_label = resolved_target
                .map(|entry| entry.canonical_label().to_string())
                .unwrap_or_else(|| host_target_label().to_string());
            let target_triple = target.map(|entry| entry.clang_triple().to_string());
            let wasm_target = target.map(BuildTarget::is_wasm).unwrap_or(false);
            let effective_opt_level = level.chosen().unwrap_or_default();
            let codegen_options = CodegenOptions {
                // The counts of a place need the files and lines of the code.
                debug_info: debug_info || count_memory,
                // The reader of the counts knows functions and no blocks in them. The
                // addresses of WebAssembly have 32 bits.
                debug_variables: debug_info && !count_memory && !wasm_target,
                functions: match all_functions {
                    true => FunctionSet::All,
                    false => FunctionSet::Reached,
                },
                enums: match wasm_target {
                    true => EnumStorage::Pointers32,
                    false => EnumStorage::Pointers64,
                },
            };

            if wasm_target && artifact != BuildArtifact::Exe {
                eprintln!("--target wasm32 currently supports --artifact exe only");
                return Ok(EXIT_USAGE_ERROR);
            }
            let runtime = RuntimeInstrumentationOptions {
                count_memory,
                system_allocator,
                ..RuntimeInstrumentationOptions::from_env()
            };
            if let Some(problem) =
                runtime.problem_of_counting(target_triple.as_deref(), artifact.to_codegen())
            {
                eprintln!("{problem}");
                return Ok(EXIT_USAGE_ERROR);
            }

            if static_link && artifact != BuildArtifact::Exe {
                eprintln!("--static-link is supported only with --artifact exe");
                return Ok(EXIT_USAGE_ERROR);
            }
            if static_link
                && !target
                    .map(|entry| entry.supports_static_link())
                    .unwrap_or(cfg!(target_os = "linux"))
            {
                eprintln!(
                    "--static-link currently supports linux targets only; requested target={target_label}"
                );
                return Ok(EXIT_USAGE_ERROR);
            }

            if let Some(expected) = verify_hash.as_deref() {
                if !is_valid_sha256_hex(expected) {
                    eprintln!("--verify-hash must be a 64-character SHA256 hex digest");
                    return Ok(EXIT_USAGE_ERROR);
                }
            }

            if input.is_dir() {
                if wasm_target {
                    eprintln!("--target wasm32 is not supported for workspace builds");
                    return Ok(EXIT_USAGE_ERROR);
                }
                match workspace_build_plan(&input) {
                    Ok(Some(plan)) => {
                        if output.is_some() {
                            eprintln!("--output is not supported for workspace builds");
                            return Ok(EXIT_USAGE_ERROR);
                        }
                        if verify_hash.is_some() || manifest.is_some() {
                            eprintln!(
                                "--verify-hash and --manifest are not supported for workspace builds"
                            );
                            eprintln!(
                                "help: build a workspace member entry path to emit hermetic artifacts"
                            );
                            return Ok(EXIT_USAGE_ERROR);
                        }
                        if static_link {
                            eprintln!("--static-link is not supported for workspace builds");
                            return Ok(EXIT_USAGE_ERROR);
                        }
                        if count_memory {
                            eprintln!("--count-memory is not supported for workspace builds");
                            return Ok(EXIT_USAGE_ERROR);
                        }

                        let workspace_artifact = match artifact {
                            BuildArtifact::Exe => BuildArtifact::Lib,
                            other => other,
                        };

                        for member in &plan.members {
                            let entry = member.root.join(&member.main);
                            let link = resolve_native_link_options(&member.root)?;
                            let front =
                                run_frontend_without_tests(&entry, FrontendOptions { offline })?;
                            let mut diagnostics = front.diagnostics.clone();
                            if !has_errors(&diagnostics) {
                                diagnostics.extend(front.broken_cost_contracts(&Settings {
                                    artifact: workspace_artifact.to_codegen(),
                                    link: &link,
                                    is_wasm: false,
                                }));
                                diagnostics
                                    .extend(front.broken_panic_setting(artifact.to_codegen()));
                            }
                            if has_errors(&diagnostics) {
                                print!("{}", diagnostics_pretty(&diagnostics));
                                return Ok(EXIT_DIAGNOSTIC_ERROR);
                            }
                            print_build_warnings(&front, &diagnostics);
                            let lowered = front.lowered_for(workspace_artifact.to_codegen(), &link);
                            let llvm = match emit_llvm_from_lowered(
                                lowered,
                                Some(&front.resolution),
                                &entry.to_string_lossy(),
                                codegen_options,
                            ) {
                                Ok(v) => v,
                                Err(diags) => {
                                    print!("{}", diagnostics_pretty(&diags));
                                    return Ok(EXIT_DIAGNOSTIC_ERROR);
                                }
                            };
                            let compile = CompileOptions {
                                debug_info,
                                opt_level: effective_opt_level,
                                target_triple: target_triple.clone(),
                                static_link: false,
                                link,
                            };
                            if emit_llvm {
                                let artifact = workspace_artifact.to_codegen();
                                println!("; package {}", member.name);
                                print!("{}", llvm_text(&llvm.llvm_ir, artifact, compile, runtime)?);
                                continue;
                            }
                            let out = workspace_output_path(
                                &plan.root,
                                &member.name,
                                &entry,
                                workspace_artifact,
                                target,
                            );
                            if let Some(parent) = out.parent() {
                                std::fs::create_dir_all(parent)?;
                            }
                            let work = WorkDir::new("workspace-build")?;
                            let made = work.path().join("library");
                            compile_with_clang_artifact_with_options(
                                &llvm.llvm_ir,
                                &made,
                                work.path(),
                                workspace_artifact.to_codegen(),
                                compile,
                            )?;
                            // The file stays as it is when it is the same, also its time.
                            let made = std::fs::read(&made)?;
                            if std::fs::read(&out).is_ok_and(|old| old == made) {
                                println!("up-to-date {}", out.display());
                                continue;
                            }
                            std::fs::write(&out, made)?;
                            println!("built {}", out.display());
                        }
                        EXIT_OK
                    }
                    Ok(None) => {
                        let project_root = find_project_root(&input);
                        let link = resolve_native_link_options(&project_root)?;
                        let build = Settings {
                            artifact: artifact.to_codegen(),
                            link: &link,
                            is_wasm: wasm_target,
                        };
                        let checked = run_frontend_for_build(
                            &input,
                            FrontendOptions { offline },
                            build,
                            target_triple.as_deref(),
                        )?;
                        let front = checked.frontend();
                        let diagnostics = checked.diagnostics();
                        if has_errors(&diagnostics) {
                            print!("{}", diagnostics_pretty(&diagnostics));
                            EXIT_DIAGNOSTIC_ERROR
                        } else {
                            print_build_warnings(front, &diagnostics);
                            let lowered = checked.lowered();
                            let llvm = match emit_llvm_from_lowered(
                                lowered,
                                Some(&front.resolution),
                                &input.to_string_lossy(),
                                codegen_options,
                            ) {
                                Ok(v) => v,
                                Err(diags) => {
                                    print!("{}", diagnostics_pretty(&diags));
                                    return Ok(EXIT_DIAGNOSTIC_ERROR);
                                }
                            };

                            let compile = CompileOptions {
                                debug_info,
                                opt_level: effective_opt_level,
                                target_triple: target_triple.clone(),
                                static_link,
                                link: link.clone(),
                            };
                            if emit_llvm {
                                let artifact = artifact.to_codegen();
                                print!("{}", llvm_text(&llvm.llvm_ir, artifact, compile, runtime)?);
                                return Ok(EXIT_OK);
                            }
                            let out = output.unwrap_or_else(|| {
                                default_build_output_name(&input, artifact, target)
                            });
                            let work = WorkDir::new("build")?;
                            let counted = count_memory.then_some(count_memory::CountedBuild {
                                front,
                                input: &input,
                                artifact: artifact.to_codegen(),
                                target: &target_label,
                                opt_level: effective_opt_level,
                                count_every_copy: false,
                                default_output: Some(count_memory::DEFAULT_OUTPUT),
                            });
                            let llvm_ir = match &counted {
                                Some(build) => build.instrument(&llvm.llvm_ir)?,
                                None => llvm.llvm_ir,
                            };
                            compile_with_clang_artifact_with_options_and_runtime(
                                &llvm_ir,
                                &out,
                                work.path(),
                                artifact.to_codegen(),
                                compile,
                                runtime,
                            )?;
                            if let Some(message) = process_built_artifact(
                                &input,
                                &out,
                                artifact,
                                verify_hash.as_deref(),
                                manifest.as_deref(),
                                &target_label,
                                static_link,
                            )? {
                                eprintln!("{message}");
                                return Ok(EXIT_DIAGNOSTIC_ERROR);
                            }
                            println!("built {}", out.display());
                            EXIT_OK
                        }
                    }
                    Err(diag) => {
                        print!("{}", diagnostics_pretty(&[diag]));
                        EXIT_DIAGNOSTIC_ERROR
                    }
                }
            } else {
                let project_root = find_project_root(&input);
                let link = resolve_native_link_options(&project_root)?;
                let build = Settings {
                    artifact: artifact.to_codegen(),
                    link: &link,
                    is_wasm: wasm_target,
                };
                let checked = run_frontend_for_build(
                    &input,
                    FrontendOptions { offline },
                    build,
                    target_triple.as_deref(),
                )?;
                let front = checked.frontend();
                let diagnostics = checked.diagnostics();
                if has_errors(&diagnostics) {
                    print!("{}", diagnostics_pretty(&diagnostics));
                    EXIT_DIAGNOSTIC_ERROR
                } else {
                    print_build_warnings(front, &diagnostics);
                    let lowered = checked.lowered();
                    let llvm = match emit_llvm_from_lowered(
                        lowered,
                        Some(&front.resolution),
                        &input.to_string_lossy(),
                        codegen_options,
                    ) {
                        Ok(v) => v,
                        Err(diags) => {
                            print!("{}", diagnostics_pretty(&diags));
                            return Ok(EXIT_DIAGNOSTIC_ERROR);
                        }
                    };

                    let compile = CompileOptions {
                        debug_info,
                        opt_level: effective_opt_level,
                        target_triple: target_triple.clone(),
                        static_link,
                        link: link.clone(),
                    };
                    if emit_llvm {
                        let artifact = artifact.to_codegen();
                        print!("{}", llvm_text(&llvm.llvm_ir, artifact, compile, runtime)?);
                        return Ok(EXIT_OK);
                    }
                    let out = output
                        .unwrap_or_else(|| default_build_output_name(&input, artifact, target));
                    let work = WorkDir::new("build")?;
                    let counted = count_memory.then_some(count_memory::CountedBuild {
                        front,
                        input: &input,
                        artifact: artifact.to_codegen(),
                        target: &target_label,
                        opt_level: effective_opt_level,
                        count_every_copy: false,
                        default_output: Some(count_memory::DEFAULT_OUTPUT),
                    });
                    let llvm_ir = match &counted {
                        Some(build) => build.instrument(&llvm.llvm_ir)?,
                        None => llvm.llvm_ir,
                    };
                    compile_with_clang_artifact_with_options_and_runtime(
                        &llvm_ir,
                        &out,
                        work.path(),
                        artifact.to_codegen(),
                        compile,
                        runtime,
                    )?;
                    if let Some(message) = process_built_artifact(
                        &input,
                        &out,
                        artifact,
                        verify_hash.as_deref(),
                        manifest.as_deref(),
                        &target_label,
                        static_link,
                    )? {
                        eprintln!("{message}");
                        return Ok(EXIT_DIAGNOSTIC_ERROR);
                    }
                    println!("built {}", out.display());
                    EXIT_OK
                }
            }
        }
        Command::Doc {
            input,
            output,
            format,
            offline,
        } => {
            let front = run_frontend_with_options(&input, FrontendOptions { offline })?;
            if has_errors(&front.diagnostics) {
                print!("{}", diagnostics_pretty(&front.diagnostics));
                EXIT_DIAGNOSTIC_ERROR
            } else {
                let format = match format {
                    DocFormatArg::All => DocFormat::All,
                    DocFormatArg::Html => DocFormat::Html,
                    DocFormatArg::Markdown => DocFormat::Markdown,
                    DocFormatArg::Json => DocFormat::Json,
                };
                let out = generate_docs(&front, &output, &input, format)?;
                println!("generated {}", out.primary_path.display());
                EXIT_OK
            }
        }
        Command::StdCompat { check, baseline } => {
            let current = collect_std_api_snapshot(&default_std_root()?)?;
            if check {
                let baseline_text = std::fs::read_to_string(&baseline)?;
                let baseline_snapshot = serde_json::from_str::<StdApiSnapshot>(&baseline_text)?;
                let report = compare_snapshots(&current, &baseline_snapshot);
                if !report.is_compatible() {
                    eprintln!("error[E6002]: std compatibility check failed");
                    for item in &report.breaking {
                        eprintln!(
                            "  removed or changed: {} {} {}",
                            item.module, item.kind, item.signature
                        );
                    }
                    for change in &report.breaking_modes {
                        eprintln!("  {change}");
                    }
                    if !report.breaking_modes.is_empty() {
                        eprintln!(
                            "  help: a caller loses a unique value that the function takes; only read the parameter, or add a new function"
                        );
                    }
                    for change in &report.breaking_changes {
                        eprintln!("  {change}");
                    }
                    if !report.breaking_changes.is_empty() {
                        eprintln!(
                            "  help: a caller that uses the value again sees the change; change a map that the function makes, or add a new function"
                        );
                    }
                    for change in &report.breaking_visibilities {
                        eprintln!("  {change}");
                    }
                    for symbol in &report.breaking_marks {
                        eprintln!(
                            "  `#[unstable]` on a part that programs can use: {} {}",
                            symbol.module, symbol.signature
                        );
                    }
                    eprintln!("  help: keep APIs compatible or deprecate first before removal");
                    EXIT_DIAGNOSTIC_ERROR
                } else {
                    println!(
                        "std compatibility check: ok ({} additions)",
                        report.additions.len()
                    );
                    if baseline_snapshot.schema_version < MODES_SCHEMA_VERSION {
                        println!("  the baseline has no parameter modes, so they are not compared");
                    }
                    if baseline_snapshot.schema_version < VISIBILITY_SCHEMA_VERSION {
                        println!("  the baseline has no visibilities, so they are not compared");
                    }
                    if baseline_snapshot.schema_version < CHANGES_SCHEMA_VERSION {
                        println!(
                            "  the baseline has no changed parameters, so they are not compared"
                        );
                    }
                    for change in &report.compatible_changes {
                        println!("  compatible: {change}");
                    }
                    for change in &report.compatible_modes {
                        println!("  compatible: {change}");
                    }
                    for change in &report.compatible_visibilities {
                        println!("  compatible: {change}");
                    }
                    EXIT_OK
                }
            } else {
                println!("{}", serde_json::to_string_pretty(&current)?);
                EXIT_OK
            }
        }
        Command::VerifyIntrinsics { input, json } => {
            let report = verify_intrinsics(&input)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else if report.ok {
                println!(
                    "verify-intrinsics: ok ({} declarations across {} files)",
                    report.intrinsic_declarations, report.files_scanned
                );
            } else {
                eprintln!(
                    "verify-intrinsics: failed ({} issue(s), {} declarations across {} files)",
                    report.issue_count, report.intrinsic_declarations, report.files_scanned
                );
                for issue in &report.issues {
                    eprintln!(
                        "  - [{}] {}:{}..{} {}",
                        issue.code, issue.file, issue.span.start, issue.span.end, issue.message
                    );
                    if let Some(found_signature) = &issue.found_signature {
                        eprintln!("    found: {found_signature}");
                    }
                    if let Some(expected_signatures) = &issue.expected_signatures {
                        eprintln!("    expected: {}", expected_signatures.join(" | "));
                    }
                    if let Some(runtime_symbol) = &issue.runtime_symbol {
                        eprintln!("    runtime-symbol: {runtime_symbol}");
                    }
                }
            }
            if report.ok {
                EXIT_OK
            } else {
                EXIT_DIAGNOSTIC_ERROR
            }
        }
        Command::Diff {
            before: Some(before),
            after: Some(after),
            fail_on_regression,
            json,
            ..
        } => {
            let comparison = Comparison::of_files(&before, &after);
            if json {
                println!("{}", comparison.to_json()?);
            } else {
                print!("{}", compare::render(&comparison));
            }
            match &comparison.error {
                Some(error) => {
                    eprintln!("diff: {}", error.message);
                    EXIT_USAGE_ERROR
                }
                None if fail_on_regression && comparison.has_regression() => EXIT_DIAGNOSTIC_ERROR,
                None => EXIT_OK,
            }
        }
        Command::Diff {
            behavior: true,
            fail_on_difference,
            max_steps,
            json,
            old_file: Some(old),
            new_file: Some(new),
            ..
        } => {
            let report = behavior_diff::diff_files(&old, &new, max_steps)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else if report.error.is_none() {
                print!("{}", behavior_diff::render(&report));
            }
            match &report.error {
                Some(error) => {
                    if !json {
                        eprint!("{}", diagnostics_pretty(&error.diagnostics));
                    }
                    eprintln!("diff: {}", error.message);
                    EXIT_DIAGNOSTIC_ERROR
                }
                None if fail_on_difference && report.has_difference() => EXIT_DIAGNOSTIC_ERROR,
                None => EXIT_OK,
            }
        }
        Command::Review {
            path,
            base,
            head,
            json,
            solver,
            offline,
            timeout,
            seed,
            max_steps,
            accept,
            reason,
            sandbox_config,
            evidence,
            require_evidence,
            bug_fix,
        } => {
            if accept.len() != reason.len() || reason.iter().any(|it| it.trim().is_empty()) {
                eprintln!("review: each `--accept` needs its own `--reason` with a text");
                return Ok(EXIT_USAGE_ERROR);
            }
            if let Some(path) = &sandbox_config {
                if !review::is_path_in_project(path) {
                    eprintln!(
                        "review: `--sandbox-config` needs a path in the project, and `{path}` is \
                         none"
                    );
                    return Ok(EXIT_USAGE_ERROR);
                }
            }
            let report = review::review(review::Options {
                path,
                base,
                head,
                solver,
                offline,
                timeout,
                seed: resolve_test_seed(seed),
                max_steps,
                sandbox_config,
                evidence,
                require_evidence,
                bug_fix,
                accept: accept.into_iter().zip(reason).collect(),
            })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", review::render(&report));
            }
            match report.verdict {
                review::Verdict::Pass => EXIT_OK,
                review::Verdict::Findings => EXIT_DIAGNOSTIC_ERROR,
                review::Verdict::Incomplete => EXIT_INTERNAL_ERROR,
            }
        }
        Command::Diff {
            fail_on_breaking,
            old_file,
            new_file,
            ..
        } => match semantic_diff::diff_files(
            &old_file.unwrap_or_default(),
            &new_file.unwrap_or_default(),
        ) {
            Ok(report) => {
                println!("{}", serde_json::to_string_pretty(&report)?);
                if fail_on_breaking && report.summary.breaking > 0 {
                    EXIT_DIAGNOSTIC_ERROR
                } else {
                    EXIT_OK
                }
            }
            Err(err) => {
                eprintln!("diff: {err}");
                EXIT_DIAGNOSTIC_ERROR
            }
        },
        Command::Lsp => {
            lsp::run_stdio()?;
            EXIT_OK
        }
        Command::Daemon => {
            daemon::run_stdio()?;
            EXIT_OK
        }
        Command::Repl { json } => {
            run_repl(json)?;
            EXIT_OK
        }
        Command::Test {
            path,
            mode,
            filter,
            seed,
            replay,
            output_dir,
            json,
            update_golden,
            check_golden,
            timeout,
            jobs,
            level,
        } => {
            let mut effective_path = path.clone();
            let mut effective_mode = mode;
            let mut effective_filter = filter;
            let mut effective_seed = seed;
            let mut opt_level = level.chosen();
            let mut replay_trace_id: Option<String> = None;
            let mut replay_time_ms: Option<String> = None;
            let mut replay_mock_no_real_io: Option<bool> = None;
            let mut replay_mock_io_capture: Option<bool> = None;

            if let Some(replay_ref) = replay {
                let loaded = load_test_replay_artifact(&path, output_dir.as_deref(), &replay_ref)?;
                effective_path = loaded.path;
                effective_mode = loaded.mode;
                effective_filter = loaded.filter;
                effective_seed = Some(loaded.seed);
                opt_level = opt_level.or(Some(loaded.opt_level));
                replay_trace_id = loaded.trace_id;
                replay_time_ms = Some(loaded.time_ms);
                replay_mock_no_real_io = Some(loaded.mock_no_real_io);
                replay_mock_io_capture = Some(loaded.mock_io_capture);
            }

            let golden_mode = if update_golden {
                GoldenMode::Update
            } else if check_golden {
                GoldenMode::Check
            } else {
                GoldenMode::Legacy
            };
            let test_seed = resolve_test_seed(effective_seed);
            let isolation = apply_test_runtime_env_overrides(
                replay_time_ms.as_deref(),
                replay_trace_id.as_deref(),
                replay_mock_no_real_io,
                replay_mock_io_capture,
            );
            let report_result = (|| -> anyhow::Result<aicore::test_harness::HarnessReport> {
                let settings = RunSettings {
                    jobs: jobs.unwrap_or_else(default_jobs),
                    opt_level: opt_level.unwrap_or_default(),
                    ..RunSettings::with_timeout(timeout)
                };
                let mut report = run_harness_with_settings(
                    &effective_path,
                    effective_mode.to_harness_mode(),
                    golden_mode,
                    &settings,
                )?;
                if matches!(effective_mode, TestModeArg::All) {
                    let attr_report = run_attribute_tests_with_settings(
                        &effective_path,
                        effective_filter.as_deref(),
                        test_seed,
                        &settings,
                    )?;
                    let prop_report = run_property_tests_with_settings(
                        &effective_path,
                        effective_filter.as_deref(),
                        test_seed,
                        &settings,
                    )?;

                    if attr_report.total > 0 {
                        merge_harness_reports(&mut report, attr_report);
                    }
                    if prop_report.total > 0 {
                        merge_harness_reports(&mut report, prop_report);
                    }
                }
                report.warnings = settings.take_warnings();
                Ok(report)
            })();
            restore_test_runtime_env(isolation);
            let mut report = report_result?;

            let has_own_dir = output_dir.is_some();
            let output_dir = output_dir.unwrap_or_else(|| default_test_output_dir(&effective_path));
            let written = if has_own_dir {
                std::fs::create_dir_all(&output_dir)
            } else {
                create_ignored_dir(&output_dir)
            }
            .map_err(anyhow::Error::from)
            .and_then(|()| {
                write_test_files(
                    &output_dir,
                    &effective_path,
                    effective_mode,
                    effective_filter,
                    test_seed,
                    &mut report,
                )
            });
            if let Err(error) = written {
                // The report must not get lost with its file.
                print_harness_report(&report);
                anyhow::bail!(
                    "cannot write the results of the tests to {}: {error}; `--output-dir` names another folder",
                    output_dir.display()
                );
            }

            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print_harness_report(&report);
            }
            if report.failed > 0 {
                EXIT_DIAGNOSTIC_ERROR
            } else {
                EXIT_OK
            }
        }
        Command::Testgen {
            strategy,
            target,
            project,
            emit_dir,
            seed,
            solver,
            json,
        } => {
            let project_root = resolve_project_root(&project);
            let response = match testgen::generate(
                &project_root,
                strategy.to_strategy(),
                &target,
                seed,
                emit_dir.as_deref(),
                solver,
            ) {
                Ok(response) => response,
                Err(err) => {
                    eprintln!("testgen: {err}");
                    return Ok(EXIT_DIAGNOSTIC_ERROR);
                }
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&response)?);
            } else {
                println!("{}", testgen::format_text(&response));
            }
            EXIT_OK
        }
        Command::Checkpoint { command, json } => {
            let result = match command {
                CheckpointSubcommand::Create { project } => {
                    let project_root = resolve_project_root(&project);
                    let response = match checkpoint::create_checkpoint(&project_root) {
                        Ok(response) => response,
                        Err(err) => {
                            eprintln!("checkpoint: {err}");
                            return Ok(EXIT_DIAGNOSTIC_ERROR);
                        }
                    };
                    if json {
                        println!("{}", serde_json::to_string_pretty(&response)?);
                    } else {
                        println!("{}", checkpoint::format_create_text(&response));
                    }
                    EXIT_OK
                }
                CheckpointSubcommand::List { project } => {
                    let project_root = resolve_project_root(&project);
                    let response = match checkpoint::list_checkpoints(&project_root) {
                        Ok(response) => response,
                        Err(err) => {
                            eprintln!("checkpoint: {err}");
                            return Ok(EXIT_DIAGNOSTIC_ERROR);
                        }
                    };
                    if json {
                        println!("{}", serde_json::to_string_pretty(&response)?);
                    } else {
                        println!("{}", checkpoint::format_list_text(&response));
                    }
                    EXIT_OK
                }
                CheckpointSubcommand::Restore {
                    checkpoint: id,
                    project,
                } => {
                    let project_root = resolve_project_root(&project);
                    let response = match checkpoint::restore_checkpoint(&project_root, &id) {
                        Ok(response) => response,
                        Err(err) => {
                            eprintln!("checkpoint: {err}");
                            return Ok(EXIT_DIAGNOSTIC_ERROR);
                        }
                    };
                    if json {
                        println!("{}", serde_json::to_string_pretty(&response)?);
                    } else {
                        println!("{}", checkpoint::format_restore_text(&response));
                    }
                    EXIT_OK
                }
                CheckpointSubcommand::Diff {
                    checkpoint: id,
                    to,
                    project,
                } => {
                    let project_root = resolve_project_root(&project);
                    let response =
                        match checkpoint::diff_checkpoint(&project_root, &id, to.as_deref()) {
                            Ok(response) => response,
                            Err(err) => {
                                eprintln!("checkpoint: {err}");
                                return Ok(EXIT_DIAGNOSTIC_ERROR);
                            }
                        };
                    if json {
                        println!("{}", serde_json::to_string_pretty(&response)?);
                    } else {
                        println!("{}", checkpoint::format_diff_text(&response));
                    }
                    EXIT_OK
                }
            };
            result
        }
        Command::Session { command, json } => {
            let result = match command {
                SessionSubcommand::Create {
                    project,
                    label,
                    now_ms,
                } => {
                    let project_root = resolve_project_root(&project);
                    let response =
                        match session::create_session(&project_root, label.as_deref(), now_ms) {
                            Ok(response) => response,
                            Err(err) => {
                                eprintln!("session: {err}");
                                return Ok(EXIT_DIAGNOSTIC_ERROR);
                            }
                        };
                    if json {
                        println!("{}", serde_json::to_string_pretty(&response)?);
                    } else {
                        println!("{}", session::format_create_text(&response));
                    }
                    EXIT_OK
                }
                SessionSubcommand::List { project, now_ms } => {
                    let project_root = resolve_project_root(&project);
                    let response = match session::list_sessions(&project_root, now_ms) {
                        Ok(response) => response,
                        Err(err) => {
                            eprintln!("session: {err}");
                            return Ok(EXIT_DIAGNOSTIC_ERROR);
                        }
                    };
                    if json {
                        println!("{}", serde_json::to_string_pretty(&response)?);
                    } else {
                        println!("{}", session::format_list_text(&response));
                    }
                    EXIT_OK
                }
                SessionSubcommand::Lock { command } => match command {
                    SessionLockSubcommand::Acquire {
                        session: session_id,
                        target,
                        lease_ms,
                        operation_id,
                        project,
                        now_ms,
                    } => {
                        let project_root = resolve_project_root(&project);
                        let response = match session::acquire_lock(
                            &project_root,
                            &session_id,
                            &target,
                            lease_ms,
                            operation_id.as_deref(),
                            now_ms,
                        ) {
                            Ok(response) => response,
                            Err(err) => {
                                eprintln!("session: {err}");
                                return Ok(EXIT_DIAGNOSTIC_ERROR);
                            }
                        };
                        if json {
                            println!("{}", serde_json::to_string_pretty(&response)?);
                        } else {
                            println!("{}", session::format_lock_text(&response));
                        }
                        if response.ok {
                            EXIT_OK
                        } else {
                            EXIT_DIAGNOSTIC_ERROR
                        }
                    }
                    SessionLockSubcommand::Release {
                        session: session_id,
                        target,
                        project,
                        now_ms,
                    } => {
                        let project_root = resolve_project_root(&project);
                        let response = match session::release_lock(
                            &project_root,
                            &session_id,
                            &target,
                            now_ms,
                        ) {
                            Ok(response) => response,
                            Err(err) => {
                                eprintln!("session: {err}");
                                return Ok(EXIT_DIAGNOSTIC_ERROR);
                            }
                        };
                        if json {
                            println!("{}", serde_json::to_string_pretty(&response)?);
                        } else {
                            println!("{}", session::format_lock_text(&response));
                        }
                        if response.ok {
                            EXIT_OK
                        } else {
                            EXIT_DIAGNOSTIC_ERROR
                        }
                    }
                },
                SessionSubcommand::Conflicts { plan, project } => {
                    let project_root = resolve_project_root(&project);
                    let response = match session::detect_conflicts(&project_root, &plan) {
                        Ok(response) => response,
                        Err(err) => {
                            eprintln!("session: {err}");
                            return Ok(EXIT_DIAGNOSTIC_ERROR);
                        }
                    };
                    if json {
                        println!("{}", serde_json::to_string_pretty(&response)?);
                    } else {
                        println!("{}", session::format_conflicts_text(&response));
                    }
                    if response.ok {
                        EXIT_OK
                    } else {
                        EXIT_DIAGNOSTIC_ERROR
                    }
                }
                SessionSubcommand::Merge {
                    plan,
                    project,
                    offline,
                    now_ms,
                } => {
                    let project_root = resolve_project_root(&project);
                    let response =
                        match session::validate_merge(&project_root, &plan, offline, now_ms) {
                            Ok(response) => response,
                            Err(err) => {
                                eprintln!("session: {err}");
                                return Ok(EXIT_DIAGNOSTIC_ERROR);
                            }
                        };
                    if json {
                        println!("{}", serde_json::to_string_pretty(&response)?);
                    } else {
                        println!("{}", session::format_merge_text(&response));
                    }
                    if response.valid {
                        EXIT_OK
                    } else {
                        EXIT_DIAGNOSTIC_ERROR
                    }
                }
            };
            result
        }
        Command::Grammar { ebnf, json } => {
            debug_assert!(ebnf ^ json);
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&grammar_contract_json())?
                );
            } else {
                print!("{GRAMMAR_EBNF}");
            }
            EXIT_OK
        }
        Command::Debug { command } => match command {
            DebugSubcommand::Dap { adapter, args } => run_debug_dap(adapter, &args)?,
        },
        Command::PortTables => {
            println!("{}", serde_json::to_string_pretty(&port_tables::tables()?)?);
            EXIT_OK
        }
        Command::Contract {
            json,
            accept_versions,
        } => {
            let contract = contract_json(&accept_versions);
            let protocol = &contract["protocol"];
            let compatible = protocol["compatible"].as_bool().unwrap_or(true);
            if json {
                println!("{}", serde_json::to_string_pretty(&contract)?);
            } else {
                println!(
                    "AICore CLI contract v{}",
                    contract["version"].as_str().unwrap_or("1.0")
                );
                println!(
                    "protocol selected version: {}",
                    protocol["selected_version"].as_str().unwrap_or("none")
                );
                println!("exit codes:");
                println!("  {} -> success", EXIT_OK);
                println!("  {} -> diagnostics/runtime failure", EXIT_DIAGNOSTIC_ERROR);
                println!("  {} -> command-line usage error", EXIT_USAGE_ERROR);
                println!("  {} -> internal/tooling failure", EXIT_INTERNAL_ERROR);
            }
            if compatible {
                EXIT_OK
            } else {
                if !json {
                    eprintln!(
                        "error: requested protocol versions are incompatible with supported versions"
                    );
                }
                EXIT_DIAGNOSTIC_ERROR
            }
        }
        Command::Run(options) => {
            exit_code_of_run(run_program(&options), options.propagate_exit_code)?
        }
    };

    Ok(exit)
}

/// How `aic run` ended.
enum RunEnd {
    /// `aic` has this exit code, because it could not start the program.
    NotStarted(i32),
    Program(ExitStatus),
}

/// The exit code of `aic run`. When it is the one of the program, a failure of `aic`
/// needs a line that tells it apart.
fn exit_code_of_run(end: anyhow::Result<RunEnd>, is_of_program: bool) -> anyhow::Result<i32> {
    let code = match &end {
        Ok(RunEnd::Program(status)) if is_of_program => return Ok(exit_code_of_program(*status)),
        Ok(RunEnd::Program(status)) if status.success() => EXIT_OK,
        Ok(RunEnd::Program(_)) => EXIT_DIAGNOSTIC_ERROR,
        Ok(RunEnd::NotStarted(code)) => *code,
        Err(_) => EXIT_INTERNAL_ERROR,
    };
    if is_of_program {
        eprintln!("aic run: exit code {code} is from `aic`, not from the program");
    }
    end.map(|_| code)
}

/// The exit code of a program. For one that a signal ended, it is the same as in a shell.
fn exit_code_of_program(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        eprintln!("aic run: signal {signal} ended the program");
        return 128 + signal;
    }
    status.code().unwrap_or(EXIT_DIAGNOSTIC_ERROR)
}

fn run_program(options: &RunArgs) -> anyhow::Result<RunEnd> {
    let policy = match &options.sandbox_config {
        Some(config_path) => load_sandbox_policy(config_path)?,
        None => options.sandbox.to_profile().policy(),
    };
    if !cfg!(target_os = "linux") && policy.limits.is_some() {
        eprintln!(
            "sandbox profile '{}' requires Linux `prlimit`; use --sandbox none",
            policy.profile
        );
        return Ok(RunEnd::NotStarted(EXIT_USAGE_ERROR));
    }
    let not_with_profile = [
        (options.check_leaks, "--check-leaks"),
        (options.asan, "--asan"),
        (options.tsan, "--tsan"),
        (options.count_every_copy, "--count-every-copy"),
        (options.count_memory, "--count-memory"),
        (options.system_allocator, "--system-allocator"),
    ];
    for (is_set, flag) in not_with_profile {
        if options.profile && is_set {
            eprintln!("{flag} is not supported with --profile");
            return Ok(RunEnd::NotStarted(EXIT_USAGE_ERROR));
        }
    }
    let opt_level = options.level.chosen().unwrap_or_default();
    if options.profile {
        return profile::run_profiled(profile::RunProfileOptions {
            input: &options.input,
            offline: options.offline,
            opt_level,
            args: &options.args,
            policy: &policy,
            output_path: &options.profile_output,
        });
    }

    let runtime = RuntimeInstrumentationOptions {
        check_leaks: options.check_leaks,
        asan: options.asan
            || (!options.tsan && !options.count_memory && env_flag_enabled("AIC_RUN_ASAN")),
        tsan: options.tsan,
        count_memory: options.count_memory,
        check_proofs: env_flag_enabled("AIC_CHECK_PROOFS"),
        system_allocator: options.system_allocator,
    };
    let counts = std::path::absolute(&options.count_memory_output)?;
    let work = WorkDir::new("run")?;
    let out = work.path().join("aicore_run_bin");
    let build_code = build_file(options, &policy, opt_level, &out, &work, runtime)?;
    if build_code != EXIT_OK {
        return Ok(RunEnd::NotStarted(build_code));
    }
    let trace_id = telemetry::current_trace_id();
    let execute_started = Instant::now();
    let variables: &[(&str, &Path)] = match options.count_memory {
        true => &[(count_memory::OUTPUT_VARIABLE, &counts)],
        false => &[],
    };
    let status = run_with_policy(&out, &options.args, &policy, Some(&trace_id), variables)?;
    if options.count_memory {
        if let Some(problem) = count_memory::problem_of_report(&counts) {
            eprintln!("aic run: {problem}");
        }
    }
    let attrs = BTreeMap::from([
        (
            "input".to_string(),
            serde_json::json!(options.input.display().to_string()),
        ),
        (
            "profile".to_string(),
            serde_json::json!(policy.profile.clone()),
        ),
    ]);
    telemetry::emit_phase(
        "run",
        "execute",
        if status.success() { "ok" } else { "error" },
        execute_started.elapsed(),
        attrs.clone(),
    );
    telemetry::emit_metric(
        "run",
        "exit_code",
        status.code().unwrap_or(-1) as f64,
        attrs,
    );
    Ok(RunEnd::Program(status))
}

fn run_debug_dap(adapter: Option<PathBuf>, args: &[String]) -> anyhow::Result<i32> {
    let adapter_path = resolve_debug_adapter_executable(adapter.as_deref())?;
    let mut command = ProcessCommand::new(&adapter_path);
    command
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    let status = command
        .status()
        .map_err(|err| anyhow::anyhow!("failed to start `{}`: {err}", adapter_path.display()))?;
    Ok(status.code().unwrap_or(EXIT_INTERNAL_ERROR))
}

fn resolve_debug_adapter_executable(explicit: Option<&Path>) -> anyhow::Result<PathBuf> {
    if let Some(path) = explicit {
        if is_executable_file(path) {
            return Ok(path.to_path_buf());
        }
        anyhow::bail!(
            "debug adapter path is not executable: {}",
            path.to_string_lossy()
        );
    }

    if let Some(raw) = env::var_os("AIC_DEBUG_ADAPTER") {
        let path = PathBuf::from(raw);
        if is_executable_file(&path) {
            return Ok(path);
        }
        anyhow::bail!(
            "AIC_DEBUG_ADAPTER is set but not executable: {}",
            path.to_string_lossy()
        );
    }

    for candidate in ["lldb-dap", "lldb-vscode"] {
        if let Some(path) = find_executable_on_path(candidate) {
            return Ok(path);
        }
    }

    anyhow::bail!(
        "unable to locate a debug adapter backend. Install `lldb-dap` (or `lldb-vscode`) \
and ensure it is on PATH, or pass `aic debug dap --adapter /path/to/lldb-dap`"
    );
}

fn find_executable_on_path(command: &str) -> Option<PathBuf> {
    let path_value = env::var_os("PATH")?;
    let has_extension = Path::new(command).extension().is_some();
    #[cfg(windows)]
    let path_exts = env::var_os("PATHEXT")
        .and_then(|raw| raw.into_string().ok())
        .unwrap_or_else(|| ".EXE;.CMD;.BAT;.COM".to_string())
        .split(';')
        .filter_map(|value| {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_ascii_lowercase())
            }
        })
        .collect::<Vec<_>>();

    for dir in env::split_paths(&path_value) {
        if cfg!(windows) && !has_extension {
            #[cfg(windows)]
            {
                for ext in &path_exts {
                    let candidate = dir.join(format!("{command}{ext}"));
                    if is_executable_file(&candidate) {
                        return Some(candidate);
                    }
                }
            }
        } else {
            let candidate = dir.join(command);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[derive(Debug, Clone, PartialEq)]
enum ReplValue {
    Int(i64),
    Float(f64),
    Bool(bool),
    String(String),
    Unit,
}

impl ReplValue {
    fn type_name(&self) -> &'static str {
        match self {
            ReplValue::Int(_) => "Int",
            ReplValue::Float(_) => "Float",
            ReplValue::Bool(_) => "Bool",
            ReplValue::String(_) => "String",
            ReplValue::Unit => "Unit",
        }
    }

    fn render_text(&self) -> String {
        match self {
            ReplValue::Int(v) => v.to_string(),
            ReplValue::Float(v) => {
                let mut text = v.to_string();
                if !text.contains('.') && !text.contains('e') && !text.contains('E') {
                    text.push_str(".0");
                }
                text
            }
            ReplValue::Bool(v) => v.to_string(),
            ReplValue::String(v) => format!("{v:?}"),
            ReplValue::Unit => "()".to_string(),
        }
    }

    fn to_json_value(&self) -> serde_json::Value {
        match self {
            ReplValue::Int(v) => serde_json::json!(v),
            ReplValue::Float(v) => serde_json::json!(v),
            ReplValue::Bool(v) => serde_json::json!(v),
            ReplValue::String(v) => serde_json::json!(v),
            ReplValue::Unit => serde_json::Value::Null,
        }
    }
}

#[derive(Debug, Clone)]
struct ReplBinding {
    value: ReplValue,
    mutable: bool,
}

#[derive(Debug, Default)]
struct ReplState {
    env: BTreeMap<String, ReplBinding>,
}

impl ReplState {
    fn new() -> Self {
        let mut state = Self::default();
        state.set_last(ReplValue::Unit);
        state
    }

    fn set_last(&mut self, value: ReplValue) {
        self.env.insert(
            "_".to_string(),
            ReplBinding {
                value,
                mutable: true,
            },
        );
    }
}

#[derive(Debug, Clone)]
struct ReplEvalResult {
    value: ReplValue,
    binding: Option<String>,
}

#[derive(Debug, Default)]
struct ReplHistory {
    entries: Vec<String>,
}

impl ReplHistory {
    fn push(&mut self, line: &str) {
        self.entries.push(line.to_string());
    }

    fn latest(&self) -> Option<&str> {
        self.entries.last().map(String::as_str)
    }

    fn by_index(&self, one_based_index: usize) -> Option<&str> {
        one_based_index
            .checked_sub(1)
            .and_then(|index| self.entries.get(index))
            .map(String::as_str)
    }
}

fn run_repl(json: bool) -> anyhow::Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut state = ReplState::new();
    let mut history = ReplHistory::default();

    if json {
        repl_emit_json(
            &mut stdout,
            &serde_json::json!({
                "event": "ready",
                "mode": "json",
                "commands": [":type <expr>", ":effects <fn>", ":quit"],
            }),
        )?;
    } else {
        repl_emit_text(
            &mut stdout,
            "aic repl ready (:type <expr>, :effects <fn>, :history, :quit)",
        )?;
    }

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(err) => {
                let message = format!("stdin read failed: {err}");
                if json {
                    repl_emit_json(
                        &mut stdout,
                        &serde_json::json!({
                            "event": "error",
                            "message": message,
                        }),
                    )?;
                } else {
                    repl_emit_text(&mut stdout, &format!("error: {message}"))?;
                }
                break;
            }
        };
        let line = if json {
            line
        } else {
            repl_apply_line_editing(&line)
        };
        let mut trimmed = line.trim().to_string();
        if trimmed.is_empty() {
            continue;
        }

        if !json && trimmed == ":history" {
            repl_print_history(&mut stdout, &history)?;
            continue;
        }

        if !json {
            match repl_expand_history_command(&trimmed, &history) {
                Ok(Some(expanded)) => trimmed = expanded,
                Ok(None) => {}
                Err(message) => {
                    repl_emit_text(&mut stdout, &format!("error: {message}"))?;
                    continue;
                }
            }
        }

        if trimmed == ":quit" {
            if json {
                repl_emit_json(&mut stdout, &serde_json::json!({ "event": "bye" }))?;
            } else {
                repl_emit_text(&mut stdout, "bye")?;
            }
            break;
        }

        if !json {
            history.push(&trimmed);
        }

        if let Some(expr) = trimmed.strip_prefix(":type ") {
            let expr = expr.trim();
            match repl_eval_type(expr, &state) {
                Ok(ty) => {
                    if json {
                        repl_emit_json(
                            &mut stdout,
                            &serde_json::json!({
                                "event": "type",
                                "type": ty,
                            }),
                        )?;
                    } else {
                        repl_emit_text(&mut stdout, &ty)?;
                    }
                }
                Err(message) => {
                    if json {
                        repl_emit_json(
                            &mut stdout,
                            &serde_json::json!({
                                "event": "error",
                                "message": message,
                            }),
                        )?;
                    } else {
                        repl_emit_text(&mut stdout, &format!("error: {message}"))?;
                    }
                }
            }
            continue;
        }

        if trimmed == ":type" {
            let message = "missing expression; usage: :type <expr>".to_string();
            if json {
                repl_emit_json(
                    &mut stdout,
                    &serde_json::json!({
                        "event": "error",
                        "message": message,
                    }),
                )?;
            } else {
                repl_emit_text(&mut stdout, &format!("error: {message}"))?;
            }
            continue;
        }

        if let Some(name) = trimmed.strip_prefix(":effects ") {
            let name = name.trim();
            match repl_effects_for(name) {
                Some(effects) => {
                    if json {
                        repl_emit_json(
                            &mut stdout,
                            &serde_json::json!({
                                "event": "effects",
                                "function": name,
                                "effects": effects,
                            }),
                        )?;
                    } else {
                        repl_emit_text(
                            &mut stdout,
                            &format!("{name} effects {}", repl_effects_text(effects)),
                        )?;
                    }
                }
                None => {
                    let message = format!("unknown function `{name}`");
                    if json {
                        repl_emit_json(
                            &mut stdout,
                            &serde_json::json!({
                                "event": "error",
                                "message": message,
                            }),
                        )?;
                    } else {
                        repl_emit_text(&mut stdout, &format!("error: {message}"))?;
                    }
                }
            }
            continue;
        }

        if trimmed == ":effects" {
            let message = "missing function name; usage: :effects <fn>".to_string();
            if json {
                repl_emit_json(
                    &mut stdout,
                    &serde_json::json!({
                        "event": "error",
                        "message": message,
                    }),
                )?;
            } else {
                repl_emit_text(&mut stdout, &format!("error: {message}"))?;
            }
            continue;
        }

        if trimmed.starts_with(':') {
            let message = format!("unknown command `{trimmed}`");
            if json {
                repl_emit_json(
                    &mut stdout,
                    &serde_json::json!({
                        "event": "error",
                        "message": message,
                    }),
                )?;
            } else {
                repl_emit_text(&mut stdout, &format!("error: {message}"))?;
            }
            continue;
        }

        match parse_repl_statement(&trimmed).and_then(|stmt| eval_repl_statement(&stmt, &mut state))
        {
            Ok(result) => {
                if json {
                    repl_emit_json(
                        &mut stdout,
                        &serde_json::json!({
                            "event": "result",
                            "binding": result.binding,
                            "value": result.value.to_json_value(),
                            "type": result.value.type_name(),
                        }),
                    )?;
                } else {
                    let value = result.value.render_text();
                    let ty = result.value.type_name();
                    if let Some(name) = result.binding {
                        repl_emit_text(&mut stdout, &format!("{name} = {value} : {ty}"))?;
                    } else {
                        repl_emit_text(&mut stdout, &format!("{value} : {ty}"))?;
                    }
                }
            }
            Err(message) => {
                if json {
                    repl_emit_json(
                        &mut stdout,
                        &serde_json::json!({
                            "event": "error",
                            "message": message,
                        }),
                    )?;
                } else {
                    repl_emit_text(&mut stdout, &format!("error: {message}"))?;
                }
            }
        }
    }

    Ok(())
}

fn repl_apply_line_editing(line: &str) -> String {
    let mut edited = String::new();
    for ch in line.chars() {
        match ch {
            '\u{08}' | '\u{7f}' => {
                edited.pop();
            }
            '\u{15}' => edited.clear(),
            '\u{17}' => repl_delete_last_word(&mut edited),
            _ => edited.push(ch),
        }
    }
    edited
}

fn repl_delete_last_word(buffer: &mut String) {
    while matches!(buffer.chars().last(), Some(ch) if ch.is_whitespace()) {
        buffer.pop();
    }
    while matches!(buffer.chars().last(), Some(ch) if !ch.is_whitespace()) {
        buffer.pop();
    }
}

fn repl_print_history(out: &mut impl Write, history: &ReplHistory) -> anyhow::Result<()> {
    if history.entries.is_empty() {
        repl_emit_text(out, "history is empty")
    } else {
        for (index, entry) in history.entries.iter().enumerate() {
            repl_emit_text(out, &format!("{}: {entry}", index + 1))?;
        }
        Ok(())
    }
}

fn repl_expand_history_command(
    line: &str,
    history: &ReplHistory,
) -> Result<Option<String>, String> {
    if line == "!!" {
        return history
            .latest()
            .map(|entry| Some(entry.to_string()))
            .ok_or_else(|| "history is empty".to_string());
    }

    let Some(raw_index) = line.strip_prefix('!') else {
        return Ok(None);
    };
    if raw_index.is_empty() || !raw_index.chars().all(|ch| ch.is_ascii_digit()) {
        return Ok(None);
    }

    let index = raw_index
        .parse::<usize>()
        .map_err(|_| format!("invalid history reference `{line}`"))?;
    if index == 0 {
        return Err("history references are 1-based; use !1 for the first entry".to_string());
    }
    history
        .by_index(index)
        .map(|entry| Some(entry.to_string()))
        .ok_or_else(|| format!("history entry `{line}` not found"))
}

fn repl_emit_text(out: &mut impl Write, line: &str) -> anyhow::Result<()> {
    writeln!(out, "{line}")?;
    out.flush()?;
    Ok(())
}

fn repl_emit_json(out: &mut impl Write, payload: &serde_json::Value) -> anyhow::Result<()> {
    writeln!(out, "{}", serde_json::to_string(payload)?)?;
    out.flush()?;
    Ok(())
}

fn parse_repl_statement(line: &str) -> Result<aicore::ast::Stmt, String> {
    let statement = if line.trim_end().ends_with(';') {
        line.trim().to_string()
    } else {
        format!("{line};")
    };
    let source = format!("module repl.session;\nfn main() -> Int {{\n    {statement}\n    0\n}}\n");
    let (program, diagnostics) = parser::parse(&source, "<repl>");
    if diagnostics
        .iter()
        .any(|diag| matches!(diag.severity, Severity::Error))
    {
        return Err(repl_first_diagnostic(&diagnostics));
    }
    let program = program.ok_or_else(|| "parse failed".to_string())?;
    let main_fn = program
        .items
        .iter()
        .find_map(|item| match item {
            aicore::ast::Item::Function(func) => Some(func),
            _ => None,
        })
        .ok_or_else(|| "parse failed: wrapper function missing".to_string())?;
    let stmt = main_fn
        .body
        .stmts
        .first()
        .cloned()
        .ok_or_else(|| "expected a single-line expression".to_string())?;
    Ok(stmt)
}

fn repl_first_diagnostic(diagnostics: &[Diagnostic]) -> String {
    let diag = diagnostics
        .iter()
        .find(|diag| matches!(diag.severity, Severity::Error))
        .or_else(|| diagnostics.first());
    match diag {
        Some(diag) => {
            let severity = match diag.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
                Severity::Note => "note",
            };
            format!("{severity}[{}]: {}", diag.code, diag.message)
        }
        None => "parse failed".to_string(),
    }
}

fn repl_eval_type(expr_source: &str, state: &ReplState) -> Result<String, String> {
    let stmt = parse_repl_statement(expr_source)?;
    let expr = match stmt {
        aicore::ast::Stmt::Expr { expr, .. } => expr,
        _ => return Err(":type expects an expression".to_string()),
    };
    let value = eval_repl_expr(&expr, &state.env)?;
    Ok(value.type_name().to_string())
}

fn repl_effects_for(name: &str) -> Option<&'static [&'static str]> {
    match name {
        "print_int" | "print_float" | "print_bool" | "print_string" => Some(&["io"]),
        "len" | "replace" => Some(&[]),
        _ => None,
    }
}

fn repl_effects_text(effects: &[&str]) -> String {
    if effects.is_empty() {
        "{}".to_string()
    } else {
        format!("{{ {} }}", effects.join(", "))
    }
}

fn eval_repl_statement(
    stmt: &aicore::ast::Stmt,
    state: &mut ReplState,
) -> Result<ReplEvalResult, String> {
    match stmt {
        aicore::ast::Stmt::Let {
            name,
            mutable,
            ty,
            expr,
            ..
        } => {
            let discard = name == aicore::ast::DISCARD_BINDING;
            if !discard && state.env.contains_key(name) {
                return Err(format!("`{name}` is already defined"));
            }
            let value = eval_repl_expr(expr, &state.env)?;
            if let Some(expected) = ty {
                let expected_name = repl_type_expr_name(expected)?;
                if expected_name != value.type_name() {
                    return Err(format!(
                        "type mismatch in `let {name}`: expected {expected_name}, got {}",
                        value.type_name()
                    ));
                }
            }
            if !discard {
                state.env.insert(
                    name.clone(),
                    ReplBinding {
                        value: value.clone(),
                        mutable: *mutable,
                    },
                );
            }
            state.set_last(value.clone());
            Ok(ReplEvalResult {
                value,
                binding: (!discard).then(|| name.clone()),
            })
        }
        aicore::ast::Stmt::Assign {
            target,
            path,
            op,
            expr,
            span,
        } => {
            if !path.is_empty() {
                return Err(format!(
                    "cannot assign to a field or element of `{target}`: REPL values are Int, Float, Bool, String and Unit"
                ));
            }
            let value = match op {
                // `x op= e` evaluates as `x = x op e`.
                Some(op) => {
                    let combined = aicore::ast::Expr {
                        kind: aicore::ast::ExprKind::Binary {
                            op: *op,
                            lhs: Box::new(aicore::ast::Expr::var(target.clone(), *span)),
                            rhs: Box::new(expr.clone()),
                        },
                        span: *span,
                    };
                    eval_repl_expr(&combined, &state.env)?
                }
                None => eval_repl_expr(expr, &state.env)?,
            };
            let Some(binding) = state.env.get_mut(target) else {
                return Err(format!("unknown variable `{target}`"));
            };
            if !binding.mutable {
                return Err(format!("cannot assign to immutable binding `{target}`"));
            }
            if binding.value.type_name() != value.type_name() {
                return Err(format!(
                    "type mismatch in assignment to `{target}`: expected {}, got {}",
                    binding.value.type_name(),
                    value.type_name()
                ));
            }
            binding.value = value.clone();
            state.set_last(value.clone());
            Ok(ReplEvalResult {
                value,
                binding: Some(target.clone()),
            })
        }
        aicore::ast::Stmt::Expr { expr, .. } => {
            let value = eval_repl_expr(expr, &state.env)?;
            state.set_last(value.clone());
            Ok(ReplEvalResult {
                value,
                binding: None,
            })
        }
        _ => Err("unsupported statement in repl; use expressions, let, or assignment".to_string()),
    }
}

fn repl_type_expr_name(ty: &aicore::ast::TypeExpr) -> Result<&'static str, String> {
    match &ty.kind {
        aicore::ast::TypeKind::Unit => Ok("Unit"),
        aicore::ast::TypeKind::DynTrait { trait_name } => Err(format!(
            "dyn trait annotation `dyn {trait_name}` is not supported in repl"
        )),
        aicore::ast::TypeKind::Named { name, args } => {
            if !args.is_empty() {
                return Err("generic type annotations are not supported in repl".to_string());
            }
            match name.as_str() {
                "Int" => Ok("Int"),
                "Float" | "Float64" => Ok("Float"),
                "Bool" => Ok("Bool"),
                "Char" => Ok("Int"),
                "String" => Ok("String"),
                "Unit" => Ok("Unit"),
                other => Err(format!("unsupported type annotation `{other}` in repl")),
            }
        }
        aicore::ast::TypeKind::WithEffects { .. } => {
            Err("function types are not supported in repl".to_string())
        }
        aicore::ast::TypeKind::Hole => {
            Err("typed hole `_` annotations are not supported in repl".to_string())
        }
    }
}

fn eval_repl_expr(
    expr: &aicore::ast::Expr,
    env: &BTreeMap<String, ReplBinding>,
) -> Result<ReplValue, String> {
    use aicore::ast::{BinOp, ExprKind, UnaryOp};

    match &expr.kind {
        ExprKind::Int(v, ..) => i64::try_from(*v).map(ReplValue::Int).map_err(|_| {
            format!("integer literal {v} is out of range for Int (the repl evaluates Int values)")
        }),
        ExprKind::Float(v, ..) => Ok(ReplValue::Float(*v)),
        ExprKind::Bool(v) => Ok(ReplValue::Bool(*v)),
        ExprKind::Char(v) => Ok(ReplValue::Int(*v as i64)),
        ExprKind::String(v) => Ok(ReplValue::String(v.clone())),
        ExprKind::Unit => Ok(ReplValue::Unit),
        ExprKind::Var(name) => env
            .get(name)
            .map(|binding| binding.value.clone())
            .ok_or_else(|| format!("unknown variable `{name}`")),
        ExprKind::Unary { op, expr } => {
            // `-literal` is a constant, so `-9223372036854775808` is
            // `Int`'s minimum although `9223372036854775808` alone is not
            // an `Int`.
            if let (UnaryOp::Neg, ExprKind::Int(magnitude, ..)) = (op, &expr.kind) {
                return u64::try_from(*magnitude)
                    .ok()
                    .and_then(|magnitude| 0i64.checked_sub_unsigned(magnitude))
                    .map(ReplValue::Int)
                    .ok_or_else(|| {
                        format!(
                            "integer literal -{magnitude} is out of range for Int (the repl evaluates Int values)"
                        )
                    });
            }
            let value = eval_repl_expr(expr, env)?;
            match op {
                UnaryOp::Neg => match value {
                    ReplValue::Int(v) => {
                        let negated = v.checked_neg();
                        let negated = negated.ok_or_else(|| repl_overflow("neg", "negation"))?;
                        Ok(ReplValue::Int(negated))
                    }
                    ReplValue::Float(v) => Ok(ReplValue::Float(-v)),
                    other => Err(format!(
                        "unary `-` expects number, got {}",
                        other.type_name()
                    )),
                },
                UnaryOp::Not => match value {
                    ReplValue::Bool(v) => Ok(ReplValue::Bool(!v)),
                    other => Err(format!("unary `!` expects Bool, got {}", other.type_name())),
                },
                UnaryOp::BitNot => match value {
                    ReplValue::Int(v) => Ok(ReplValue::Int(!v)),
                    other => Err(format!("unary `~` expects Int, got {}", other.type_name())),
                },
            }
        }
        ExprKind::Binary { op, lhs, rhs } => {
            if matches!(op, BinOp::And) {
                let left = eval_repl_expr(lhs, env)?;
                let ReplValue::Bool(left_bool) = left else {
                    return Err("`&&` expects Bool operands".to_string());
                };
                if !left_bool {
                    return Ok(ReplValue::Bool(false));
                }
                let right = eval_repl_expr(rhs, env)?;
                let ReplValue::Bool(right_bool) = right else {
                    return Err("`&&` expects Bool operands".to_string());
                };
                return Ok(ReplValue::Bool(right_bool));
            }
            if matches!(op, BinOp::Or) {
                let left = eval_repl_expr(lhs, env)?;
                let ReplValue::Bool(left_bool) = left else {
                    return Err("`||` expects Bool operands".to_string());
                };
                if left_bool {
                    return Ok(ReplValue::Bool(true));
                }
                let right = eval_repl_expr(rhs, env)?;
                let ReplValue::Bool(right_bool) = right else {
                    return Err("`||` expects Bool operands".to_string());
                };
                return Ok(ReplValue::Bool(right_bool));
            }

            let left = eval_repl_expr(lhs, env)?;
            let right = eval_repl_expr(rhs, env)?;
            match op {
                BinOp::Add => match (left, right) {
                    (ReplValue::Int(a), ReplValue::Int(b)) => {
                        let sum = a.checked_add(b);
                        let sum = sum.ok_or_else(|| repl_overflow("add", "addition"))?;
                        Ok(ReplValue::Int(sum))
                    }
                    (ReplValue::Float(a), ReplValue::Float(b)) => Ok(ReplValue::Float(a + b)),
                    (ReplValue::Int(a), ReplValue::Float(b)) => Ok(ReplValue::Float(a as f64 + b)),
                    (ReplValue::Float(a), ReplValue::Int(b)) => Ok(ReplValue::Float(a + b as f64)),
                    (ReplValue::String(a), ReplValue::String(b)) => {
                        Ok(ReplValue::String(format!("{a}{b}")))
                    }
                    (a, b) => Err(format!(
                        "`+` expects (Int,Int), (Float,Float), or (String,String); got ({},{})",
                        a.type_name(),
                        b.type_name()
                    )),
                },
                BinOp::Sub => repl_eval_numeric_binop(
                    left,
                    right,
                    "-",
                    |a, b| {
                        let difference = a.checked_sub(b);
                        difference.ok_or_else(|| repl_overflow("sub", "subtraction"))
                    },
                    |a, b| a - b,
                ),
                BinOp::Mul => repl_eval_numeric_binop(
                    left,
                    right,
                    "*",
                    |a, b| {
                        let product = a.checked_mul(b);
                        product.ok_or_else(|| repl_overflow("mul", "multiplication"))
                    },
                    |a, b| a * b,
                ),
                BinOp::Div => match (left, right) {
                    (ReplValue::Int(_), ReplValue::Int(0)) => {
                        Err("division by zero is not allowed".to_string())
                    }
                    (ReplValue::Int(a), ReplValue::Int(b)) => {
                        let quotient = a.checked_div(b);
                        let quotient = quotient.ok_or_else(|| repl_overflow("div", "division"))?;
                        Ok(ReplValue::Int(quotient))
                    }
                    (ReplValue::Float(_), ReplValue::Float(0.0))
                    | (ReplValue::Float(_), ReplValue::Int(0))
                    | (ReplValue::Int(_), ReplValue::Float(0.0)) => {
                        Err("division by zero is not allowed".to_string())
                    }
                    (ReplValue::Float(a), ReplValue::Float(b)) => Ok(ReplValue::Float(a / b)),
                    (ReplValue::Int(a), ReplValue::Float(b)) => Ok(ReplValue::Float(a as f64 / b)),
                    (ReplValue::Float(a), ReplValue::Int(b)) => Ok(ReplValue::Float(a / b as f64)),
                    (a, b) => Err(format!(
                        "`/` expects numeric operands, got ({},{})",
                        a.type_name(),
                        b.type_name()
                    )),
                },
                BinOp::Mod => match (left, right) {
                    (ReplValue::Int(_), ReplValue::Int(0)) => {
                        Err("modulo by zero is not allowed".to_string())
                    }
                    // `MIN % -1` is 0.
                    (ReplValue::Int(a), ReplValue::Int(b)) => Ok(ReplValue::Int(a.wrapping_rem(b))),
                    (a, b) => Err(format!(
                        "`%` expects Int operands, got ({},{})",
                        a.type_name(),
                        b.type_name()
                    )),
                },
                BinOp::BitAnd => match (left, right) {
                    (ReplValue::Int(a), ReplValue::Int(b)) => Ok(ReplValue::Int(a & b)),
                    (a, b) => Err(format!(
                        "`&` expects Int operands, got ({},{})",
                        a.type_name(),
                        b.type_name()
                    )),
                },
                BinOp::BitOr => match (left, right) {
                    (ReplValue::Int(a), ReplValue::Int(b)) => Ok(ReplValue::Int(a | b)),
                    (a, b) => Err(format!(
                        "`|` expects Int operands, got ({},{})",
                        a.type_name(),
                        b.type_name()
                    )),
                },
                BinOp::BitXor => match (left, right) {
                    (ReplValue::Int(a), ReplValue::Int(b)) => Ok(ReplValue::Int(a ^ b)),
                    (a, b) => Err(format!(
                        "`^` expects Int operands, got ({},{})",
                        a.type_name(),
                        b.type_name()
                    )),
                },
                BinOp::Shl => match (left, right) {
                    (ReplValue::Int(a), ReplValue::Int(b)) => {
                        let amount = repl_shift_amount("shl", b)?;
                        Ok(ReplValue::Int(a << amount))
                    }
                    (a, b) => Err(format!(
                        "`<<` expects Int operands, got ({},{})",
                        a.type_name(),
                        b.type_name()
                    )),
                },
                BinOp::Shr => match (left, right) {
                    (ReplValue::Int(a), ReplValue::Int(b)) => {
                        let amount = repl_shift_amount("shr", b)?;
                        Ok(ReplValue::Int(a >> amount))
                    }
                    (a, b) => Err(format!(
                        "`>>` expects Int operands, got ({},{})",
                        a.type_name(),
                        b.type_name()
                    )),
                },
                BinOp::Ushr => match (left, right) {
                    (ReplValue::Int(a), ReplValue::Int(b)) => {
                        let amount = repl_shift_amount("ushr", b)?;
                        Ok(ReplValue::Int(((a as u64) >> amount) as i64))
                    }
                    (a, b) => Err(format!(
                        "`>>>` expects Int operands, got ({},{})",
                        a.type_name(),
                        b.type_name()
                    )),
                },
                BinOp::Eq => Ok(ReplValue::Bool(repl_eq_values(&left, &right)?)),
                BinOp::Ne => Ok(ReplValue::Bool(!repl_eq_values(&left, &right)?)),
                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                    repl_eval_order_comparison(*op, left, right)
                }
                BinOp::And | BinOp::Or => {
                    Err("internal repl error: short-circuit op not handled".to_string())
                }
            }
        }
        kind => Err(format!(
            "unsupported expression in repl: {}",
            repl_expr_kind_name(kind)
        )),
    }
}

/// The text of the panic that the operation has in a program.
fn repl_overflow(op: &str, noun: &str) -> String {
    format!("integer_overflow{{op:{op},type:Int}}: Int {noun} overflows")
}

fn repl_shift_amount(op: &str, amount: i64) -> Result<u32, String> {
    let bits = u32::try_from(amount).ok().filter(|bits| *bits < 64);
    bits.ok_or_else(|| {
        format!("shift_out_of_range{{op:{op},type:Int}}: Int shift amount is not in 0..64")
    })
}

fn repl_eval_numeric_binop(
    left: ReplValue,
    right: ReplValue,
    op_name: &str,
    int_op: fn(i64, i64) -> Result<i64, String>,
    float_op: fn(f64, f64) -> f64,
) -> Result<ReplValue, String> {
    match (left, right) {
        (ReplValue::Int(a), ReplValue::Int(b)) => int_op(a, b).map(ReplValue::Int),
        (ReplValue::Float(a), ReplValue::Float(b)) => Ok(ReplValue::Float(float_op(a, b))),
        (ReplValue::Int(a), ReplValue::Float(b)) => Ok(ReplValue::Float(float_op(a as f64, b))),
        (ReplValue::Float(a), ReplValue::Int(b)) => Ok(ReplValue::Float(float_op(a, b as f64))),
        (a, b) => Err(format!(
            "`{op_name}` expects numeric operands, got ({},{})",
            a.type_name(),
            b.type_name()
        )),
    }
}

fn repl_eq_values(left: &ReplValue, right: &ReplValue) -> Result<bool, String> {
    match (left, right) {
        (ReplValue::Int(a), ReplValue::Int(b)) => Ok(a == b),
        (ReplValue::Float(a), ReplValue::Float(b)) => Ok(a == b),
        (ReplValue::Int(a), ReplValue::Float(b)) => Ok((*a as f64) == *b),
        (ReplValue::Float(a), ReplValue::Int(b)) => Ok(*a == (*b as f64)),
        (ReplValue::Bool(a), ReplValue::Bool(b)) => Ok(a == b),
        (ReplValue::String(a), ReplValue::String(b)) => Ok(a == b),
        (ReplValue::Unit, ReplValue::Unit) => Ok(true),
        (a, b) => Err(format!(
            "cannot compare equality between {} and {}",
            a.type_name(),
            b.type_name()
        )),
    }
}

fn repl_eval_order_comparison(
    op: aicore::ast::BinOp,
    left: ReplValue,
    right: ReplValue,
) -> Result<ReplValue, String> {
    use aicore::ast::BinOp;

    let result = match (left, right) {
        (ReplValue::Int(a), ReplValue::Int(b)) => repl_apply_order(op, a, b),
        (ReplValue::Float(a), ReplValue::Float(b)) => repl_apply_order(op, a, b),
        (ReplValue::Int(a), ReplValue::Float(b)) => repl_apply_order(op, a as f64, b),
        (ReplValue::Float(a), ReplValue::Int(b)) => repl_apply_order(op, a, b as f64),
        (ReplValue::String(a), ReplValue::String(b)) => repl_apply_order(op, a, b),
        (a, b) => {
            return Err(format!(
                "`{}` expects comparable operands, got ({},{})",
                match op {
                    BinOp::Lt => "<",
                    BinOp::Le => "<=",
                    BinOp::Gt => ">",
                    BinOp::Ge => ">=",
                    BinOp::Add
                    | BinOp::Sub
                    | BinOp::Mul
                    | BinOp::Div
                    | BinOp::Mod
                    | BinOp::BitAnd
                    | BinOp::BitOr
                    | BinOp::BitXor
                    | BinOp::Shl
                    | BinOp::Shr
                    | BinOp::Ushr
                    | BinOp::Eq
                    | BinOp::Ne
                    | BinOp::And
                    | BinOp::Or => "?",
                },
                a.type_name(),
                b.type_name()
            ));
        }
    };
    Ok(ReplValue::Bool(result))
}

fn repl_apply_order<T: PartialOrd>(op: aicore::ast::BinOp, left: T, right: T) -> bool {
    use aicore::ast::BinOp;

    match op {
        BinOp::Lt => left < right,
        BinOp::Le => left <= right,
        BinOp::Gt => left > right,
        BinOp::Ge => left >= right,
        BinOp::Add
        | BinOp::Sub
        | BinOp::Mul
        | BinOp::Div
        | BinOp::Mod
        | BinOp::BitAnd
        | BinOp::BitOr
        | BinOp::BitXor
        | BinOp::Shl
        | BinOp::Shr
        | BinOp::Ushr
        | BinOp::Eq
        | BinOp::Ne
        | BinOp::And
        | BinOp::Or => false,
    }
}

fn repl_expr_kind_name(kind: &aicore::ast::ExprKind) -> &'static str {
    match kind {
        aicore::ast::ExprKind::Int(..) => "integer literal",
        aicore::ast::ExprKind::Float(..) => "float literal",
        aicore::ast::ExprKind::Bool(_) => "bool literal",
        aicore::ast::ExprKind::Char(_) => "char literal",
        aicore::ast::ExprKind::String(_) => "string literal",
        aicore::ast::ExprKind::Unit => "unit literal",
        aicore::ast::ExprKind::Var(_) => "variable",
        aicore::ast::ExprKind::Call { .. } => "function call",
        aicore::ast::ExprKind::TemplateLiteral { .. } => "template literal",
        aicore::ast::ExprKind::Closure { .. } => "closure",
        aicore::ast::ExprKind::If { .. } => "if expression",
        aicore::ast::ExprKind::While { .. } => "while expression",
        aicore::ast::ExprKind::Loop { .. } => "loop expression",
        aicore::ast::ExprKind::Break { .. } => "break expression",
        aicore::ast::ExprKind::Continue { .. } => "continue expression",
        aicore::ast::ExprKind::Return { .. } => "return expression",
        aicore::ast::ExprKind::Match { .. } => "match expression",
        aicore::ast::ExprKind::Binary { .. } => "binary expression",
        aicore::ast::ExprKind::Unary { .. } => "unary expression",
        aicore::ast::ExprKind::Borrow { .. } => "borrow expression",
        aicore::ast::ExprKind::Await { .. } => "await expression",
        aicore::ast::ExprKind::Try { .. } => "try expression",
        aicore::ast::ExprKind::UnsafeBlock { .. } => "unsafe block",
        aicore::ast::ExprKind::Block { .. } => "block",
        aicore::ast::ExprKind::StructInit { .. } => "struct initializer",
        aicore::ast::ExprKind::FieldAccess { .. } => "field access",
    }
}

fn merge_harness_reports(
    base: &mut aicore::test_harness::HarnessReport,
    mut extra: aicore::test_harness::HarnessReport,
) {
    base.total += extra.total;
    base.passed += extra.passed;
    base.failed += extra.failed;

    for (category, count) in extra.by_category {
        *base.by_category.entry(category).or_default() += count;
    }
    base.cases.append(&mut extra.cases);
}

fn resolve_test_seed(cli_seed: Option<u64>) -> u64 {
    if let Some(seed) = cli_seed {
        return seed;
    }

    std::env::var("AIC_TEST_SEED")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TestReplayArtifact {
    schema: String,
    replay_id: String,
    path: String,
    mode: String,
    filter: Option<String>,
    seed: u64,
    opt_level: OptimizationLevel,
    time_ms: String,
    mock_no_real_io: bool,
    mock_io_capture: bool,
    trace_id: Option<String>,
    failed_cases: Vec<String>,
    generated_at_ms: u64,
}

#[derive(Debug, Clone)]
struct LoadedTestReplayArtifact {
    path: PathBuf,
    mode: TestModeArg,
    filter: Option<String>,
    seed: u64,
    opt_level: OptimizationLevel,
    time_ms: String,
    mock_no_real_io: bool,
    mock_io_capture: bool,
    trace_id: Option<String>,
}

#[derive(Debug, Clone)]
struct EnvGuard(Vec<(String, Option<String>)>);

const TEST_RESULTS_FILE: &str = "test_results.json";
const TEST_REPLAY_DIR: &str = "replay";
const TEST_REPLAY_SCHEMA: &str = "aic-test-replay-v2";
/// How many replay files stay in a folder. The oldest ones go first.
const TEST_REPLAY_LIMIT: usize = 20;

fn default_test_output_dir(path: &Path) -> PathBuf {
    find_project_root(path).join(".aic-cache").join("test")
}

fn current_time_ms_string() -> String {
    std::env::var("AIC_TEST_TIME_MS").unwrap_or_else(|_| "1767225600000".to_string())
}

fn current_trace_id() -> Option<String> {
    std::env::var("AIC_TRACE_ID")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Reads a replay file. `replay_ref` is its path or its id. The path of the tests in
/// it starts at the root of the project of `base_path`.
fn load_test_replay_artifact(
    base_path: &Path,
    output_dir: Option<&Path>,
    replay_ref: &str,
) -> anyhow::Result<LoadedTestReplayArtifact> {
    let mut artifact_path = PathBuf::from(replay_ref);
    if !artifact_path.is_file() {
        artifact_path = output_dir
            .map(Path::to_path_buf)
            .unwrap_or_else(|| default_test_output_dir(base_path))
            .join(TEST_REPLAY_DIR)
            .join(format!("{replay_ref}.json"));
    }
    let text = std::fs::read_to_string(&artifact_path).map_err(|err| {
        anyhow::anyhow!(
            "failed to read replay artifact {} ({err})",
            artifact_path.display()
        )
    })?;
    let artifact: TestReplayArtifact = serde_json::from_str(&text).map_err(|err| {
        anyhow::anyhow!(
            "failed to parse replay artifact {} ({err})",
            artifact_path.display()
        )
    })?;
    if artifact.schema != TEST_REPLAY_SCHEMA {
        anyhow::bail!(
            "unsupported replay schema `{}` in {}; run the tests again for a new file",
            artifact.schema,
            artifact_path.display()
        );
    }
    let Some(mode) = TestModeArg::parse(&artifact.mode) else {
        anyhow::bail!(
            "invalid replay mode `{}` in {}",
            artifact.mode,
            artifact_path.display()
        );
    };
    let root = find_project_root(base_path);
    let path = if artifact.path == "." {
        project_dir(&root).to_path_buf()
    } else {
        root.join(artifact.path)
    };
    Ok(LoadedTestReplayArtifact {
        path,
        mode,
        filter: artifact.filter,
        seed: artifact.seed,
        opt_level: artifact.opt_level,
        time_ms: artifact.time_ms,
        mock_no_real_io: artifact.mock_no_real_io,
        mock_io_capture: artifact.mock_io_capture,
        trace_id: artifact.trace_id,
    })
}

fn set_env_guarded(name: &str, value: Option<String>, guard: &mut EnvGuard) {
    let previous = std::env::var(name).ok();
    guard.0.push((name.to_string(), previous));
    if let Some(value) = value {
        std::env::set_var(name, value);
    } else {
        std::env::remove_var(name);
    }
}

fn apply_test_runtime_env_overrides(
    replay_time_ms: Option<&str>,
    replay_trace_id: Option<&str>,
    replay_mock_no_real_io: Option<bool>,
    replay_mock_io_capture: Option<bool>,
) -> EnvGuard {
    let mut guard = EnvGuard(Vec::new());
    if let Some(value) = replay_time_ms {
        set_env_guarded("AIC_TEST_TIME_MS", Some(value.to_string()), &mut guard);
    }
    if let Some(value) = replay_trace_id {
        set_env_guarded("AIC_TRACE_ID", Some(value.to_string()), &mut guard);
    }
    if let Some(value) = replay_mock_no_real_io {
        set_env_guarded(
            "AIC_TEST_NO_REAL_IO",
            Some(if value { "1" } else { "0" }.to_string()),
            &mut guard,
        );
    }
    if let Some(value) = replay_mock_io_capture {
        set_env_guarded(
            "AIC_TEST_IO_CAPTURE",
            Some(if value { "1" } else { "0" }.to_string()),
            &mut guard,
        );
    }
    guard
}

fn restore_test_runtime_env(guard: EnvGuard) {
    for (name, previous) in guard.0.into_iter().rev() {
        if let Some(value) = previous {
            std::env::set_var(name, value);
        } else {
            std::env::remove_var(name);
        }
    }
}

/// Writes the results of a run of the tests, and a replay file when a test failed.
fn write_test_files(
    output_dir: &Path,
    path: &Path,
    mode: TestModeArg,
    filter: Option<String>,
    seed: u64,
    report: &mut aicore::test_harness::HarnessReport,
) -> anyhow::Result<()> {
    report.replay = if report.failed > 0 {
        let replay = persist_test_replay_artifact(output_dir, path, mode, filter, seed, report)?;
        Some(replay)
    } else {
        None
    };
    let results = report_for_file(report, &find_project_root(path))?;
    let text = serde_json::to_string_pretty(&results)? + "\n";
    std::fs::write(output_dir.join(TEST_RESULTS_FILE), text)?;
    Ok(())
}

fn persist_test_replay_artifact(
    output_dir: &Path,
    path: &Path,
    mode: TestModeArg,
    filter: Option<String>,
    seed: u64,
    report: &aicore::test_harness::HarnessReport,
) -> anyhow::Result<ReplayMetadata> {
    use std::hash::{Hash, Hasher};

    let report = &report_for_file(report, &find_project_root(path))?;
    let path = &report.root;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    mode.as_str().hash(&mut hasher);
    filter.hash(&mut hasher);
    seed.hash(&mut hasher);
    report.opt_level.as_str().hash(&mut hasher);
    for case in report.cases.iter().filter(|case| !case.passed) {
        case.file.hash(&mut hasher);
        case.details.hash(&mut hasher);
    }
    let replay_id = format!("{:016x}", hasher.finish());
    let artifact_dir = output_dir.join(TEST_REPLAY_DIR);
    std::fs::create_dir_all(&artifact_dir)?;
    let artifact_path = artifact_dir.join(format!("{replay_id}.json"));
    let generated_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis() as u64;
    let trace_id = current_trace_id();
    let artifact = TestReplayArtifact {
        schema: TEST_REPLAY_SCHEMA.to_string(),
        replay_id: replay_id.clone(),
        path: path.clone(),
        mode: mode.as_str().to_string(),
        filter,
        seed,
        opt_level: report.opt_level,
        time_ms: current_time_ms_string(),
        mock_no_real_io: std::env::var("AIC_TEST_NO_REAL_IO")
            .ok()
            .map(|value| env_flag_enabled_value(&value))
            .unwrap_or(true),
        mock_io_capture: std::env::var("AIC_TEST_IO_CAPTURE")
            .ok()
            .map(|value| env_flag_enabled_value(&value))
            .unwrap_or(true),
        trace_id: trace_id.clone(),
        failed_cases: report
            .cases
            .iter()
            .filter(|case| !case.passed)
            .map(|case| case.file.clone())
            .collect(),
        generated_at_ms,
    };
    std::fs::write(&artifact_path, serde_json::to_string_pretty(&artifact)?)?;
    remove_old_replay_files(&artifact_dir, &artifact_path)?;

    Ok(ReplayMetadata {
        replay_id,
        artifact_path: artifact_path.to_string_lossy().to_string(),
        seed: artifact.seed,
        time_ms: artifact.time_ms,
        mock_no_real_io: artifact.mock_no_real_io,
        mock_io_capture: artifact.mock_io_capture,
        trace_id,
        generated_at_ms,
    })
}

fn env_flag_enabled_value(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    !matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    )
}

/// Keeps `newest` and the replay files that are next in age, up to the limit. Other
/// files in the folder stay.
fn remove_old_replay_files(dir: &Path, newest: &Path) -> anyhow::Result<()> {
    let mut old = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let is_replay = name.strip_suffix(".json").is_some_and(|id| {
            id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        });
        if !is_replay || path == newest {
            continue;
        }
        // Another run of the tests can remove files at the same time.
        if let Ok(changed) = std::fs::metadata(&path).and_then(|data| data.modified()) {
            old.push((changed, path));
        }
    }
    old.sort();
    let extra = (old.len() + 1).saturating_sub(TEST_REPLAY_LIMIT);
    for (_, path) in old.into_iter().take(extra) {
        match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error.into());
            }
            _ => {}
        }
    }
    Ok(())
}

/// The report with paths that start at the root of the project, for a file that can
/// go to another machine or into git.
fn report_for_file(
    report: &aicore::test_harness::HarnessReport,
    root: &Path,
) -> anyhow::Result<aicore::test_harness::HarnessReport> {
    let dir = project_dir(root);
    let in_project = |path: &Path| -> std::io::Result<String> {
        let relative = relative_path(dir, path)?;
        Ok(relative.to_string_lossy().replace('\\', "/"))
    };
    let mut result = report.clone();
    result.root = in_project(Path::new(&report.root))?;
    for case in &mut result.cases {
        // A test function has `file::name`, a fixture only its file.
        case.file = match case.file.rsplit_once("::") {
            Some((file, name)) if !Path::new(&case.file).exists() => {
                format!("{}::{name}", in_project(Path::new(file))?)
            }
            _ => in_project(Path::new(&case.file))?,
        };
        for prefix in [dir.to_path_buf(), std::fs::canonicalize(dir)?] {
            if prefix.is_absolute() && prefix.parent().is_some() {
                let prefix = format!("{}{}", prefix.display(), std::path::MAIN_SEPARATOR);
                case.details = case.details.replace(&prefix, "");
            }
        }
    }
    if let Some(replay) = &mut result.replay {
        replay.artifact_path = in_project(Path::new(&replay.artifact_path))?;
    }
    Ok(result)
}

fn print_harness_report(report: &aicore::test_harness::HarnessReport) {
    use std::io::IsTerminal;

    let use_color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let green = "\u{1b}[32m";
    let red = "\u{1b}[31m";
    let yellow = "\u{1b}[33m";
    let reset = "\u{1b}[0m";
    let colorize = |text: String, color: &str| {
        if use_color {
            format!("{color}{text}{reset}")
        } else {
            text
        }
    };

    let failed_display = if report.failed == 0 {
        colorize(report.failed.to_string(), green)
    } else {
        colorize(report.failed.to_string(), red)
    };

    println!(
        "aic test: total={} passed={} failed={} level={}",
        report.total,
        report.passed,
        failed_display,
        report.opt_level.as_str()
    );
    if !report.by_category.is_empty() {
        println!("categories:");
        for (category, count) in &report.by_category {
            println!("- {}: {}", category, count);
        }
    }
    for case in &report.cases {
        let status = if case.passed {
            colorize("ok".to_string(), green)
        } else {
            colorize("fail".to_string(), red)
        };
        let details = if case.passed {
            case.details.clone()
        } else {
            colorize(case.details.clone(), yellow)
        };
        println!(
            "{} [{}] {} -> {}",
            status, case.category, case.file, details
        );
    }
    print!("{}", diagnostics_pretty(&report.warnings));
    if let Some(replay) = &report.replay {
        println!(
            "replay: id={} artifact={}",
            replay.replay_id, replay.artifact_path
        );
    }
}

/// Prints the warnings of a program that `aic build` compiles. They go to the standard
/// error, because the standard output says what was built.
fn print_build_warnings(front: &FrontendOutput, diagnostics: &[Diagnostic]) {
    let mut warnings = diagnostics.to_vec();
    warnings.extend(aicore::unused_analysis::unused_variables(front));
    sort_diagnostics(&mut warnings);
    aicore::diagnostics::dedup_diagnostics(&mut warnings);
    eprint!("{}", diagnostics_pretty(&warnings));
}

fn build_file(
    options: &RunArgs,
    policy: &SandboxPolicy,
    opt_level: OptimizationLevel,
    output: &Path,
    work: &WorkDir,
    runtime: RuntimeInstrumentationOptions,
) -> anyhow::Result<i32> {
    let input = options.input.as_path();
    let offline = options.offline;
    let project_root = find_project_root(input);
    let link = resolve_native_link_options(&project_root)?;
    let checked = run_frontend_for_build(
        input,
        FrontendOptions { offline },
        Settings::of_program(&link),
        None,
    )?;
    let front = checked.frontend();
    let mut diagnostics = checked.diagnostics();
    diagnostics.extend(policy.errors_for_c_code(front, &link, &project_root.join("aic.toml")));
    if has_errors(&diagnostics) {
        print!("{}", diagnostics_pretty(&diagnostics));
        return Ok(EXIT_DIAGNOSTIC_ERROR);
    }

    let mut lowered = checked.lowered();
    if options.count_every_copy {
        lowered.ownership.count_every_copy();
    }
    let llvm = match emit_llvm_from_lowered(
        lowered,
        Some(&front.resolution),
        &input.to_string_lossy(),
        CodegenOptions {
            debug_info: runtime.count_memory,
            ..CodegenOptions::default()
        },
    ) {
        Ok(v) => v,
        Err(diags) => {
            print!("{}", diagnostics_pretty(&diags));
            return Ok(EXIT_DIAGNOSTIC_ERROR);
        }
    };

    let mut llvm_ir = llvm.llvm_ir;
    if runtime.count_memory {
        let host_target = host_build_target().map_or_else(
            || host_target_label().to_string(),
            |target| target.canonical_label().to_string(),
        );
        let build = count_memory::CountedBuild {
            front,
            input,
            artifact: ArtifactKind::Exe,
            target: &host_target,
            opt_level,
            count_every_copy: options.count_every_copy,
            default_output: None,
        };
        llvm_ir = build.instrument(&llvm_ir)?;
    }
    compile_with_clang_artifact_with_options_and_runtime(
        &llvm_ir,
        output,
        work.path(),
        ArtifactKind::Exe,
        CompileOptions {
            debug_info: false,
            opt_level,
            target_triple: None,
            static_link: false,
            link,
        },
        runtime,
    )?;
    Ok(EXIT_OK)
}

fn typed_holes_response(holes: Vec<aicore::typecheck::TypedHole>) -> CheckHolesResponse {
    let files = holes
        .iter()
        .map(|hole| hole.file.clone())
        .collect::<BTreeSet<_>>();
    let multiple_files = files.len() > 1;

    let mut source_cache = BTreeMap::<String, String>::new();
    let mut entries = holes
        .into_iter()
        .map(|hole| {
            let source = source_cache
                .entry(hole.file.clone())
                .or_insert_with(|| fs::read_to_string(&hole.file).unwrap_or_default());
            let line = line_number_for_offset(source, hole.span.start);
            let context = if multiple_files {
                format!("{}: {}", hole.file, hole.context)
            } else {
                hole.context
            };
            CheckHoleEntry {
                line,
                inferred: hole.inferred,
                context,
            }
        })
        .collect::<Vec<_>>();
    entries.sort();
    entries.dedup();
    CheckHolesResponse { holes: entries }
}

fn line_number_for_offset(source: &str, offset: usize) -> usize {
    if source.is_empty() {
        return 1;
    }
    let bytes = source.as_bytes();
    let upto = offset.min(bytes.len());
    1 + bytes[..upto].iter().filter(|&&byte| byte == b'\n').count()
}

#[derive(Debug, Clone, Copy, Default)]
struct CheckOptions<'a> {
    offline: bool,
    show_holes: bool,
    warn_unused: bool,
    report_shares: bool,
    report_ownership: Option<&'a ownership_report::Request<'a>>,
    /// The folder of the program, for the names of the files.
    show_checks: Option<&'a Path>,
    /// The same, for the report of what the program believes.
    trust: Option<&'a Path>,
    solver: bool,
}

impl CheckOptions<'_> {
    /// A report has the places that a strict package refuses. As errors, they would leave the
    /// report empty.
    fn is_report(&self) -> bool {
        self.show_checks.is_some() || self.report_ownership.is_some() || self.trust.is_some()
    }
}

#[derive(Default)]
struct CheckData {
    diagnostics: Vec<Diagnostic>,
    holes: Vec<aicore::typecheck::TypedHole>,
    /// Only on request, and only for programs without errors.
    shares: Option<Vec<ShareEntry>>,
    /// Only on request, for each program without errors.
    costs: Vec<ownership_report::ProgramCosts>,
    /// Only on request, for each program without errors.
    checks: Vec<checks::ProgramChecks>,
    /// Only on request, for each program without errors.
    trusts: Vec<trust::ProgramTrust>,
    /// What the runs of the functions have shown. `None` when no program without errors
    /// is there.
    trials: Option<Vec<Trial>>,
}

impl CheckData {
    /// Adds the result for another program. Both can have files in common.
    fn add(&mut self, other: Self) {
        // One warning about the `std` of another compiler is enough.
        let is_about_std = |it: &Diagnostic| it.code == "E2127";
        let has_std_warning = self.diagnostics.iter().any(is_about_std);
        let new = other.diagnostics.into_iter();
        self.diagnostics
            .extend(new.filter(|it| !(has_std_warning && is_about_std(it))));
        self.holes.extend(other.holes);
        self.costs.extend(other.costs);
        self.checks.extend(other.checks);
        self.trusts.extend(other.trusts);
        if let Some(new) = other.trials {
            self.trials.get_or_insert_default().extend(new);
        }
        if let Some(new) = other.shares {
            let shares = self.shares.get_or_insert_default();
            for share in new {
                if !shares.contains(&share) {
                    shares.push(share);
                }
            }
        }
    }
}

/// Identifies what the check of `input` depends on. Empty when an error of the project,
/// such as a broken `aic.toml`, leaves this open: the diagnostics have that error.
fn fingerprint_of(input: &Path, offline: bool, has_errors: bool) -> anyhow::Result<String> {
    match compute_input_fingerprint(input, offline) {
        Err(_) if has_errors => Ok(String::new()),
        fingerprint => fingerprint,
    }
}

fn collect_check_data(input: &Path, options: CheckOptions) -> anyhow::Result<CheckData> {
    let mut unused = options.warn_unused.then(PackageItems::default);
    let mut data = collect_check_data_unpositioned(input, options, &mut unused)?;
    if let Some(unused) = unused {
        data.diagnostics.extend(unused.warnings());
        sort_diagnostics(&mut data.diagnostics);
    }
    aicore::diagnostics::dedup_diagnostics(&mut data.diagnostics);
    aicore::diagnostics::attach_line_columns(&mut data.diagnostics);
    if let Some(trials) = &mut data.trials {
        aicore::contracts::trial::attach_lines(trials, |file| {
            fs::read_to_string(file).unwrap_or_default()
        });
    }
    Ok(data)
}

fn collect_check_data_unpositioned(
    input: &Path,
    options: CheckOptions,
    unused: &mut Option<PackageItems>,
) -> anyhow::Result<CheckData> {
    let frontend = FrontendOptions {
        offline: options.offline,
    };
    let mut all = CheckData::default();
    let mut reported = checks::Reported::default();
    let mut request = aicore::package_loader::LoadRequest::for_input(input, &ON_DISK);
    let mut check = |file: &Path, last: bool| {
        if last {
            request.last_entry();
        }
        let front = match options.report_ownership {
            Some(_) => request.frontend_for_costs(file, frontend)?,
            None if options.show_holes => request.frontend(file, frontend)?,
            None => request.frontend_for_diagnostics(file, frontend)?,
        };
        let files = front.module_files.clone();
        let trials = all.trials.as_deref().unwrap_or_default();
        let unused = unused.as_mut();
        let new =
            finalize_frontend_output(front, frontend, options, trials, &mut reported, unused)?;
        all.add(new);
        Ok(files)
    };
    if !input.is_dir() {
        check(input, true)?;
        return Ok(all);
    }
    match packages_of(input) {
        Ok(packages) => {
            for (i, package) in packages.iter().enumerate() {
                check_package_entries(package, &ON_DISK, |file, last| {
                    check(file, last && i + 1 == packages.len())
                })?;
            }
        }
        Err(diag) => all.diagnostics.push(diag),
    }
    Ok(all)
}

fn finalize_frontend_output(
    mut front: FrontendOutput,
    frontend: FrontendOptions,
    options: CheckOptions,
    trials: &[Trial],
    reported: &mut checks::Reported,
    unused: Option<&mut PackageItems>,
) -> anyhow::Result<CheckData> {
    let steps = Steps {
        panics: !options.is_report(),
        // The list of the places has them all, also in a function that always fails. An error
        // for this function would leave the list empty.
        runs: options.show_checks.is_none() && options.trust.is_none(),
        known: trials,
        solver: options.solver.then_some(frontend),
    };
    let trials = complete_check(&mut front, steps, &ON_DISK, |front| {
        let Some(unused) = unused else {
            return aicore::unused_analysis::unused_variables(front);
        };
        let source = fs::read_to_string(&front.file);
        let warnings = source.map(|source| unused.add(front, frontend, &source));
        warnings.unwrap_or_default()
    })?;
    let shares =
        (options.report_shares && !has_errors(&front.diagnostics)).then(|| front.share_report());
    let checks = options
        .show_checks
        .filter(|_| !has_errors(&front.diagnostics))
        .map(|root| checks::program_checks(&front, root, reported));
    let mut trusts = Vec::new();
    if let Some(root) = options.trust.filter(|_| !has_errors(&front.diagnostics)) {
        let link = resolve_native_link_options(&find_project_root(Path::new(&front.file)))?;
        match trust::program_trust(&front, root, &link) {
            Ok(program) => trusts.push(program),
            Err(errors) => front.diagnostics.extend(errors),
        }
    }
    let mut costs = Vec::new();
    if let Some(request) = options.report_ownership {
        if !has_errors(&front.diagnostics) {
            let link = resolve_native_link_options(&find_project_root(Path::new(&front.file)))?;
            match ownership_report::program_costs(&mut front, &link, request) {
                Ok(program) => costs.push(program),
                Err(errors) => front.diagnostics.extend(errors),
            }
        }
    }
    Ok(CheckData {
        diagnostics: front.diagnostics,
        holes: front.typecheck.holes,
        shares,
        costs,
        checks: checks.into_iter().collect(),
        trusts,
        trials,
    })
}

fn collect_diagnostics(
    input: &Path,
    offline: bool,
    warn_unused: bool,
) -> anyhow::Result<Vec<Diagnostic>> {
    let options = CheckOptions {
        offline,
        warn_unused,
        ..CheckOptions::default()
    };
    Ok(collect_check_data(input, options)?.diagnostics)
}

fn resolve_native_link_options(project_root: &Path) -> anyhow::Result<LinkOptions> {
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

fn resolve_native_path(project_root: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        project_root.join(path)
    }
}

fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn process_built_artifact(
    input: &Path,
    output: &Path,
    artifact: BuildArtifact,
    verify_hash: Option<&str>,
    manifest_path: Option<&Path>,
    target: &str,
    static_link: bool,
) -> anyhow::Result<Option<String>> {
    let output_sha256 = build_output_sha256(output)?;
    if let Some(expected) = verify_hash {
        if !expected.eq_ignore_ascii_case(&output_sha256) {
            return Ok(Some(format!(
                "--verify-hash mismatch: expected {expected}, got {output_sha256}"
            )));
        }
    }

    let content_addressed_path = content_addressed_artifact_path(output, artifact, &output_sha256);
    materialize_content_addressed_artifact(output, &content_addressed_path)?;
    if let Some(manifest_path) = manifest_path {
        write_build_manifest(
            manifest_path,
            input,
            output,
            artifact,
            &output_sha256,
            &content_addressed_path,
            target,
            static_link,
        )?;
    }
    Ok(None)
}

fn build_output_sha256(output: &Path) -> anyhow::Result<String> {
    let payload = std::fs::read(output)?;
    let mut hasher = sha2::Sha256::new();
    hasher.update(payload);
    Ok(format!("{:x}", hasher.finalize()))
}

fn content_addressed_artifact_path(
    output: &Path,
    artifact: BuildArtifact,
    output_sha256: &str,
) -> PathBuf {
    let file_name = output
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("artifact"));
    aic_dir_of(output)
        .join("artifacts")
        .join(artifact.as_str())
        .join(output_sha256)
        .join(file_name)
}

/// The directory for the copies of a built file, next to it.
fn aic_dir_of(output: &Path) -> PathBuf {
    output.parent().unwrap_or(Path::new("")).join(".aic")
}

fn materialize_content_addressed_artifact(
    output: &Path,
    content_addressed_path: &Path,
) -> anyhow::Result<()> {
    create_ignored_dir(&aic_dir_of(output))?;
    if let Some(parent) = content_addressed_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(output, content_addressed_path)?;
    Ok(())
}

/// Writes the manifest of `aic build --manifest`. Its paths lead from the directory
/// of the manifest to the files, so it has no path of this machine.
fn write_build_manifest(
    manifest_path: &Path,
    input: &Path,
    output: &Path,
    artifact: BuildArtifact,
    output_sha256: &str,
    content_addressed_path: &Path,
    target: &str,
    static_link: bool,
) -> anyhow::Result<()> {
    let dir = project_dir(manifest_path.parent().unwrap_or(Path::new("")));
    std::fs::create_dir_all(dir)?;
    let manifest = serde_json::json!({
        "input_path": relative_path(dir, input)?.to_string_lossy(),
        "output_path": relative_path(dir, output)?.to_string_lossy(),
        "output_sha256": output_sha256,
        "content_addressed_artifact_path":
            relative_path(dir, content_addressed_path)?.to_string_lossy(),
        "artifact_kind": artifact.as_str(),
        "target": target,
        "static_link": static_link,
    });
    let json = serde_json::to_string_pretty(&manifest)?;
    std::fs::write(manifest_path, format!("{json}\n"))?;
    Ok(())
}

fn default_build_output_name(
    input: &Path,
    artifact: BuildArtifact,
    target: Option<BuildTarget>,
) -> PathBuf {
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("a.out");
    match artifact {
        BuildArtifact::Exe => {
            if target.map(BuildTarget::is_wasm).unwrap_or(false) {
                PathBuf::from(format!("{stem}.wasm"))
            } else {
                PathBuf::from(stem)
            }
        }
        BuildArtifact::Obj => PathBuf::from(format!("{stem}.o")),
        BuildArtifact::Lib => PathBuf::from(format!("lib{stem}.a")),
    }
}

fn workspace_output_path(
    workspace_root: &Path,
    package_name: &str,
    entry: &Path,
    artifact: BuildArtifact,
    target: Option<BuildTarget>,
) -> PathBuf {
    workspace_root
        .join("target/workspace")
        .join(package_name)
        .join(default_build_output_name(entry, artifact, target))
}

fn resolve_build_compiler_mode(
    explicit: Option<BuildCompilerModeArg>,
    allow_controlled_default: bool,
) -> Result<BuildCompilerModeArg, String> {
    if let Some(mode) = explicit {
        return Ok(mode);
    }
    let Ok(raw) = std::env::var("AIC_COMPILER_MODE") else {
        if allow_controlled_default {
            return Ok(BuildCompilerModeArg::Default);
        }
        return Ok(BuildCompilerModeArg::Reference);
    };
    match normalize_selfhost_mode(&raw) {
        Some("reference") => Ok(BuildCompilerModeArg::Reference),
        Some("experimental") => Ok(BuildCompilerModeArg::Experimental),
        Some("supported") => Ok(BuildCompilerModeArg::Supported),
        Some("default") => Ok(BuildCompilerModeArg::Default),
        Some("fallback") => Ok(BuildCompilerModeArg::Fallback),
        _ => Err(format!(
            "unsupported AIC_COMPILER_MODE `{raw}`; expected reference, experimental, supported, default, or fallback"
        )),
    }
}

fn build_request_supports_controlled_selfhost_default(
    input: &Path,
    artifact: BuildArtifact,
    target: Option<BuildTarget>,
    static_link: bool,
    debug_info: bool,
    level: LevelArgs,
    offline: bool,
    verify_hash: &Option<String>,
    manifest: &Option<PathBuf>,
) -> bool {
    artifact == BuildArtifact::Exe
        && target.is_none()
        && !static_link
        && !debug_info
        && level.chosen().is_none()
        && !offline
        && verify_hash.is_none()
        && manifest.is_none()
        && is_input_inside(input, "compiler/aic/tools/aic_selfhost")
}

/// Whether `input` is `folder` or in it. `folder` starts at the current folder.
fn is_input_inside(input: &Path, folder: &str) -> bool {
    let Ok(cwd) = std::env::current_dir() else {
        return false;
    };
    let compiler_source = cwd.join(folder);
    let input_abs = if input.is_absolute() {
        input.to_path_buf()
    } else {
        cwd.join(input)
    };
    let input_path = input_abs.canonicalize().unwrap_or(input_abs);
    let compiler_path = compiler_source.canonicalize().unwrap_or(compiler_source);
    input_path == compiler_path || input_path.starts_with(&compiler_path)
}

fn build_mode_uses_selfhost(mode: BuildCompilerModeArg) -> bool {
    matches!(
        mode,
        BuildCompilerModeArg::Experimental
            | BuildCompilerModeArg::Selfhost
            | BuildCompilerModeArg::Supported
            | BuildCompilerModeArg::Default
    )
}

fn run_selfhost_build(
    mode: BuildCompilerModeArg,
    input: PathBuf,
    output: Option<PathBuf>,
    artifact: BuildArtifact,
    target: Option<BuildTarget>,
    static_link: bool,
    debug_info: bool,
    level: LevelArgs,
    offline: bool,
    verify_hash: Option<String>,
    manifest: Option<PathBuf>,
) -> anyhow::Result<i32> {
    if mode == BuildCompilerModeArg::Experimental {
        eprintln!(
            "warning: the self-host compiler is a demonstrator, and its programs can give wrong results; leave out the compiler mode to use the Rust compiler"
        );
    } else if !is_input_inside(&input, "compiler/aic") {
        eprintln!(
            "the self-host compiler is a demonstrator for its own source in compiler/aic/, not a compiler for programs; leave out the compiler mode to use the Rust compiler"
        );
        return Ok(EXIT_USAGE_ERROR);
    }
    if artifact != BuildArtifact::Exe {
        eprintln!("self-host compiler build mode supports --artifact exe only");
        return Ok(EXIT_USAGE_ERROR);
    }
    if target.is_some() || static_link || debug_info || level.chosen().is_some() || offline {
        eprintln!(
            "self-host compiler build mode does not support --target, --static-link, --debug-info, --release, --opt-level, or --offline"
        );
        return Ok(EXIT_USAGE_ERROR);
    }
    if verify_hash.is_some() || manifest.is_some() {
        eprintln!("self-host compiler build mode does not support --verify-hash or --manifest");
        return Ok(EXIT_USAGE_ERROR);
    }

    if matches!(
        mode,
        BuildCompilerModeArg::Selfhost
            | BuildCompilerModeArg::Supported
            | BuildCompilerModeArg::Default
    ) {
        let problems = selfhost_evidence_problems(
            &selfhost_bootstrap_report_path(),
            &selfhost_provenance_path(),
        );
        if !problems.is_empty() {
            eprintln!("self-host compiler mode check failed:");
            for problem in &problems {
                eprintln!("  - {problem}");
            }
            eprintln!(
                "run make selfhost-bootstrap && make selfhost-release-provenance, or use the Rust compiler with AIC_COMPILER_MODE=fallback"
            );
            return Ok(EXIT_DIAGNOSTIC_ERROR);
        }
    }

    let Some(compiler) = resolve_selfhost_compiler_path() else {
        eprintln!(
            "self-host compiler executable not found; set AIC_SELFHOST_COMPILER or run make selfhost-bootstrap"
        );
        return Ok(EXIT_DIAGNOSTIC_ERROR);
    };
    let out = output.unwrap_or_else(|| default_build_output_name(&input, BuildArtifact::Exe, None));
    let result = ProcessCommand::new(&compiler)
        .arg("build")
        .arg(&input)
        .arg("-o")
        .arg(&out)
        .output()?;
    std::io::stdout().write_all(&result.stdout)?;
    std::io::stderr().write_all(&result.stderr)?;
    if result.status.success() {
        println!(
            "built {} with self-host compiler {}",
            out.display(),
            compiler.display()
        );
        Ok(EXIT_OK)
    } else {
        Ok(result.status.code().unwrap_or(EXIT_DIAGNOSTIC_ERROR))
    }
}

fn selfhost_bootstrap_report_path() -> PathBuf {
    std::env::var("AIC_SELFHOST_BOOTSTRAP_REPORT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("target/selfhost-bootstrap/report.json"))
}

fn selfhost_provenance_path() -> PathBuf {
    std::env::var("AIC_SELFHOST_PROVENANCE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("target/selfhost-release/provenance.json"))
}

fn resolve_selfhost_compiler_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("AIC_SELFHOST_COMPILER") {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    selfhost_compiler_candidates()
        .into_iter()
        .find(|candidate| candidate.is_file())
}

fn selfhost_compiler_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(name) = selfhost_release_artifact_name() {
        candidates.push(PathBuf::from("target/selfhost-release").join(name));
    }
    candidates.push(PathBuf::from(
        "target/selfhost-bootstrap/stage2/aic_selfhost",
    ));
    candidates.push(PathBuf::from("target/aic_selfhost_candidate"));
    candidates
}

fn selfhost_release_artifact_name() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("aicore-selfhost-compiler-linux-x64"),
        ("linux", "aarch64") => Some("aicore-selfhost-compiler-linux-arm64"),
        ("macos", "x86_64") => Some("aicore-selfhost-compiler-macos-x64"),
        ("macos", "aarch64") => Some("aicore-selfhost-compiler-macos-arm64"),
        _ => None,
    }
}

impl BuildArtifact {
    fn as_str(self) -> &'static str {
        match self {
            BuildArtifact::Exe => "exe",
            BuildArtifact::Obj => "obj",
            BuildArtifact::Lib => "lib",
        }
    }

    fn to_codegen(self) -> ArtifactKind {
        match self {
            BuildArtifact::Exe => ArtifactKind::Exe,
            BuildArtifact::Obj => ArtifactKind::Obj,
            BuildArtifact::Lib => ArtifactKind::Lib,
        }
    }
}

impl BuildTarget {
    fn canonical_label(self) -> &'static str {
        match self {
            BuildTarget::X8664Linux => "x86_64-linux",
            BuildTarget::Aarch64Linux => "aarch64-linux",
            BuildTarget::X8664Macos => "x86_64-macos",
            BuildTarget::Aarch64Macos => "aarch64-macos",
            BuildTarget::X8664Windows => "x86_64-windows",
            BuildTarget::Wasm32 => "wasm32",
        }
    }

    fn clang_triple(self) -> &'static str {
        match self {
            BuildTarget::X8664Linux => "x86_64-unknown-linux-gnu",
            BuildTarget::Aarch64Linux => "aarch64-unknown-linux-gnu",
            BuildTarget::X8664Macos => "x86_64-apple-darwin",
            BuildTarget::Aarch64Macos => "arm64-apple-darwin",
            BuildTarget::X8664Windows => "x86_64-pc-windows-msvc",
            BuildTarget::Wasm32 => "wasm32-unknown-unknown",
        }
    }

    fn supports_static_link(self) -> bool {
        matches!(self, BuildTarget::X8664Linux | BuildTarget::Aarch64Linux)
    }

    fn is_wasm(self) -> bool {
        matches!(self, BuildTarget::Wasm32)
    }
}

fn host_build_target() -> Option<BuildTarget> {
    match (std::env::consts::ARCH, std::env::consts::OS) {
        ("x86_64", "linux") => Some(BuildTarget::X8664Linux),
        ("aarch64", "linux") => Some(BuildTarget::Aarch64Linux),
        ("x86_64", "macos") => Some(BuildTarget::X8664Macos),
        ("aarch64", "macos") => Some(BuildTarget::Aarch64Macos),
        ("x86_64", "windows") => Some(BuildTarget::X8664Windows),
        _ => None,
    }
}

/// The project directory a `--project` or path argument selects.
fn resolve_project_root(path: &Path) -> PathBuf {
    project_dir(&find_project_root(path)).to_path_buf()
}
