use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

pub const CLI_CONTRACT_VERSION: &str = "1.0";
/// The name of the command, and the older names that still start it. See `src/bin/aic.rs`.
pub const CLI_NAME: &str = "liyana";
pub const CLI_FORMER_NAMES: &[&str] = &["aic"];
/// The protocol keeps the name that it had before the command became `liyana`.
pub const CLI_JSON_PROTOCOL_NAME: &str = "aic-compiler-json";
/// The version of an answer when the call names none.
pub const CLI_JSON_PROTOCOL_DEFAULT_VERSION: &str = "1.0";
/// The newest version. A command with `--protocol` gives it on demand.
pub const CLI_JSON_PROTOCOL_CURRENT_VERSION: &str = "1.2";
pub const CLI_JSON_PROTOCOL_SUPPORTED_VERSIONS: &[&str] = &[
    CLI_JSON_PROTOCOL_DEFAULT_VERSION,
    "1.1",
    CLI_JSON_PROTOCOL_CURRENT_VERSION,
];
pub const EXIT_OK: i32 = 0;
pub const EXIT_DIAGNOSTIC_ERROR: i32 = 1;
pub const EXIT_USAGE_ERROR: i32 = 2;
pub const EXIT_INTERNAL_ERROR: i32 = 3;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CommandContract {
    pub name: &'static str,
    pub description: &'static str,
    pub stable_flags: &'static [&'static str],
    pub output_modes: &'static [&'static str],
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PhaseSchemaContract {
    pub phase: &'static str,
    pub schema_path: &'static str,
    pub example_path: &'static str,
    pub description: &'static str,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SurfaceSchemaContract {
    pub surface: &'static str,
    pub schema_path: &'static str,
    pub description: &'static str,
}

pub static COMMAND_CONTRACTS: &[CommandContract] = &[
    CommandContract {
        name: "init",
        description: "Initialize a new Liyana project scaffold",
        stable_flags: &[],
        output_modes: &["text"],
    },
    CommandContract {
        name: "setup",
        description: "Install Liyana standard library into global toolchain location",
        stable_flags: &["--std-root"],
        output_modes: &["text"],
    },
    CommandContract {
        name: "cache",
        description: "Show or remove the results of earlier builds",
        stable_flags: &[],
        output_modes: &["text"],
    },
    CommandContract {
        name: "check",
        description: "Type/effect/contracts checks without compilation",
        stable_flags: &[
            "--json",
            "--sarif",
            "--offline",
            "--warn-unused",
            "--report-shares",
            "--show-panics",
            "--report-ownership",
            "--show-checks",
            "--trust",
            "--function",
            "--profile",
            "--solver",
        ],
        output_modes: &["text", "json", "sarif"],
    },
    CommandContract {
        name: "ast",
        description: "Emit typed AST+IR metadata JSON for agent tooling",
        stable_flags: &["--json", "--offline"],
        output_modes: &["json"],
    },
    CommandContract {
        name: "impact",
        description: "Analyze direct/transitive caller blast radius for a function",
        stable_flags: &["--offline"],
        output_modes: &["json"],
    },
    CommandContract {
        name: "suggest-effects",
        description:
            "Suggest missing function effects and capabilities from transitive inference data",
        stable_flags: &["--offline"],
        output_modes: &["json"],
    },
    CommandContract {
        name: "suggest-contracts",
        description: "Infer likely requires/ensures clauses from function body guards and returns",
        stable_flags: &["--json", "--offline"],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "validate-call",
        description: "Preflight callable existence and argument-type compatibility without full build",
        stable_flags: &["--arg", "--project", "--offline"],
        output_modes: &["json"],
    },
    CommandContract {
        name: "validate-type",
        description: "Preflight type-expression parsing and symbol resolution without full build",
        stable_flags: &["--project", "--offline"],
        output_modes: &["json"],
    },
    CommandContract {
        name: "suggest",
        description: "Return deterministic ranked symbol candidates for a partial name query",
        stable_flags: &["--partial", "--project", "--limit"],
        output_modes: &["json"],
    },
    CommandContract {
        name: "context",
        description: "Emit minimal dependency/caller/contracts context for a target symbol",
        stable_flags: &[
            "--for",
            "--depth",
            "--limit",
            "--cursor",
            "--project",
            "--protocol",
            "--ownership",
            "--json",
        ],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "query",
        description: "Semantic symbol query by kind/name/effects/contracts/generics",
        stable_flags: &[
            "--project",
            "--kind",
            "--name",
            "--module",
            "--effects",
            "--has-contract",
            "--has-invariant",
            "--generic-over",
            "--has-requires",
            "--has-ensures",
            "--limit",
            "--ownership",
            "--json",
        ],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "symbols",
        description: "Workspace symbol index export for agent retrieval",
        stable_flags: &["--project", "--format", "--json"],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "scaffold",
        description: "Generate typed boilerplate for structs/enums/functions/matches/tests",
        stable_flags: &[
            "subcommands:struct,enum,fn,match,test",
            "struct --field",
            "struct --with-invariant",
            "enum --variant",
            "fn --param",
            "fn --return",
            "fn --effect",
            "fn --capability",
            "fn --requires",
            "fn --ensures",
            "match --arm",
            "match --exhaustive",
            "test --for",
            "test --run-pass",
            "test --compile-fail",
            "--json",
        ],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "synthesize",
        description: "Synthesize function/test artifacts from restricted spec-first declarations",
        stable_flags: &["--from", "--project", "--emit-dir", "--json"],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "patch",
        description: "Apply or preview structured symbol-aware source edits from patch JSON",
        stable_flags: &["--preview", "--apply", "--project", "--protocol", "--json"],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "coverage",
        description: "Run the tests and report the functions that they call",
        stable_flags: &["--check", "--min", "--report", "--offline", "--timeout"],
        output_modes: &["json"],
    },
    CommandContract {
        name: "metrics",
        description: "Deterministic per-function complexity metrics and threshold checks",
        stable_flags: &["--check", "--max-cyclomatic"],
        output_modes: &["json"],
    },
    CommandContract {
        name: "bench",
        description: "Run benchmark dataset with deterministic machine-readable output",
        stable_flags: &["--budget", "--output", "--compare"],
        output_modes: &["json"],
    },
    CommandContract {
        name: "diag",
        description: "Alias of check focused on diagnostics output",
        stable_flags: &[
            "--json",
            "--sarif",
            "--offline",
            "--warn-unused",
            "subcommands:apply-fixes",
            "apply-fixes --dry-run",
            "apply-fixes --warn-unused",
        ],
        output_modes: &["text", "json", "sarif", "fix-json"],
    },
    CommandContract {
        name: "fmt",
        description: "Deterministic formatter",
        stable_flags: &["--check"],
        output_modes: &["text"],
    },
    CommandContract {
        name: "grammar",
        description: "Print frozen language grammar artifacts",
        stable_flags: &["--ebnf", "--json"],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "ir",
        description: "Emit current IR",
        stable_flags: &["--emit", "--offline"],
        output_modes: &["json", "text"],
    },
    CommandContract {
        name: "ir-migrate",
        description: "Migrate legacy IR JSON to current schema",
        stable_flags: &[],
        output_modes: &["json"],
    },
    CommandContract {
        name: "migrate",
        description: "Guided source/IR migration with deterministic report output",
        stable_flags: &["--dry-run", "--json", "--keep-names", "--report"],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "lock",
        description: "Generate deterministic package lockfile",
        stable_flags: &["--offline"],
        output_modes: &["text"],
    },
    CommandContract {
        name: "pkg",
        description: "Publish/install/search package registry workflows",
        stable_flags: &[
            "subcommands",
            "--json",
            "--registry",
            "--registry-config",
            "--token",
        ],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "build",
        description: "Build executable/object/static-library artifacts",
        stable_flags: &[
            "--artifact",
            "--compiler-mode",
            "--debug-info",
            "--release",
            "--opt-level",
            "--offline",
        ],
        output_modes: &["text"],
    },
    CommandContract {
        name: "doc",
        description: "Generate package API docs",
        stable_flags: &["--output", "--format", "--offline"],
        output_modes: &["text"],
    },
    CommandContract {
        name: "std-compat",
        description: "Std API compatibility check",
        stable_flags: &["--check", "--baseline"],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "diff",
        description: "Compare two versions: what they declare, what each function costs, or what it returns",
        stable_flags: &[
            "--semantic",
            "--fail-on-breaking",
            "--ownership",
            "--before",
            "--after",
            "--fail-on-regression",
            "--behavior",
            "--fail-on-difference",
            "--max-steps",
            "--json",
        ],
        output_modes: &["json", "text"],
    },
    CommandContract {
        name: "review",
        description: "Compare a change with a commit: contracts, tests, callers and what the code may do",
        stable_flags: &[
            "--base",
            "--head",
            "--json",
            "--solver",
            "--offline",
            "--timeout",
            "--seed",
            "--max-steps",
            "--accept",
            "--reason",
            "--sandbox-config",
            "--evidence",
            "--require-evidence",
            "--bug-fix",
        ],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "run",
        description: "Build and execute entry program",
        stable_flags: &[
            "--offline",
            "--release",
            "--opt-level",
            "--propagate-exit-code",
            "--sandbox",
            "--sandbox-config",
            "--profile",
            "--profile-output",
        ],
        output_modes: &["text", "profile-json"],
    },
    CommandContract {
        name: "explain",
        description: "Explain a diagnostic code with remediation guidance",
        stable_flags: &["--json"],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "lsp",
        description: "Run Language Server Protocol server on stdio",
        stable_flags: &[],
        output_modes: &["json-rpc"],
    },
    CommandContract {
        name: "debug",
        description: "Run Debug Adapter Protocol bridge (`liyana debug dap`)",
        stable_flags: &["subcommands:dap", "dap --adapter"],
        output_modes: &["dap-stdio"],
    },
    CommandContract {
        name: "daemon",
        description: "Run deterministic incremental check/build daemon on stdio",
        stable_flags: &[],
        output_modes: &["json-rpc"],
    },
    CommandContract {
        name: "test",
        description: "Run Liyana fixture/attribute/property test categories",
        stable_flags: &[
            "--mode",
            "--filter",
            "--seed",
            "--replay",
            "--json",
            "--output-dir",
            "--update-golden",
            "--check-golden",
            "--timeout",
            "--jobs",
            "--release",
            "--opt-level",
        ],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "testgen",
        description:
            "Generate deterministic harness fixtures from contracts, invariants, enums, and effects",
        stable_flags: &[
            "--strategy",
            "--for",
            "--project",
            "--emit-dir",
            "--seed",
            "--solver",
            "--json",
        ],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "checkpoint",
        description:
            "Create, list, diff, and restore deterministic workspace checkpoints with integrity validation",
        stable_flags: &[
            "subcommands:create,list,restore,diff",
            "--json",
            "create --project",
            "list --project",
            "restore --project",
            "diff --project",
            "diff --to",
        ],
        output_modes: &["text", "json"],
    },
    CommandContract {
        name: "session",
        description:
            "Coordinate symbol leases, review ordered changes, publish a plan and resume work",
        stable_flags: &[
            "subcommands:create,list,lock,conflicts,merge",
            "subcommands:close,plan,apply,recover,activity,handover",
            "lock acquire-many --for",
            "lock acquire-many --if-revision",
            "lock acquire-many --lease-ms",
            "lock renew --lease-ms",
            "lock renew --handle",
            "lock renew --generation",
            "lock release --handle",
            "lock release --generation",
            "close --project",
            "plan --impact",
            "plan --groups",
            "plan --limit",
            "plan --if-revision",
            "plan --offline",
            "apply --receipt",
            "apply --request-id",
            "apply --offline",
            "recover --project",
            "activity --after",
            "activity --limit",
            "handover --request-id",
            "handover --receipt",
            "--protocol",
            "lock acquire --strict",
            "conflicts --strict",
            "merge --strict",
            "--json",
            "create --project",
            "create --label",
            "create --now-ms",
            "list --project",
            "list --now-ms",
            "lock acquire --for",
            "lock acquire --lease-ms",
            "lock acquire --operation-id",
            "lock acquire --project",
            "lock acquire --now-ms",
            "lock release --for",
            "lock release --project",
            "lock release --now-ms",
            "conflicts --project",
            "conflicts --now-ms",
            "conflicts --overlap-only",
            "merge --project",
            "merge --offline",
            "merge --now-ms",
        ],
        output_modes: &["text", "json"],
    },
];

pub static PHASE_SCHEMA_CONTRACTS: &[PhaseSchemaContract] = &[
    PhaseSchemaContract {
        phase: "parse",
        schema_path: "docs/agent-tooling/schemas/parse-response.schema.json",
        example_path: "examples/agent/protocol_parse.json",
        description: "Daemon `parse` method result payload.",
    },
    PhaseSchemaContract {
        phase: "ast",
        schema_path: "docs/agent-tooling/schemas/ast-response.schema.json",
        example_path: "examples/agent/protocol_ast.md",
        description: "Typed AST/IR response with type/effect/contract/import metadata.",
    },
    PhaseSchemaContract {
        phase: "check",
        schema_path: "docs/agent-tooling/schemas/check-response.schema.json",
        example_path: "examples/agent/protocol_check.json",
        description: "Daemon `check` method result payload with cache metadata and diagnostics; also `liyana check --report-shares --json`, with `shares`, and `liyana check --show-panics --json`, with `panics`.",
    },
    PhaseSchemaContract {
        phase: "ownership",
        schema_path: "docs/agent-tooling/schemas/ownership-report.schema.json",
        example_path: "examples/agent/protocol_ownership.json",
        description: "What each function can cost: memory, copies and owners, with the reasons for what the compiler does not know.",
    },
    PhaseSchemaContract {
        phase: "show-checks",
        schema_path: "docs/agent-tooling/schemas/checks-report.schema.json",
        example_path: "examples/agent/protocol_checks.json",
        description: "The places that can stop a program, with the condition that the compiler does not prove and what it knows.",
    },
    PhaseSchemaContract {
        phase: "trust",
        schema_path: "docs/agent-tooling/schemas/trust-report.schema.json",
        example_path: "examples/agent/protocol_trust.json",
        description: "What a program believes without a proof: C functions, `unsafe` code, accepted and open places, packages that are not strict, and functions of the runtime.",
    },
    PhaseSchemaContract {
        phase: "ownership_diff",
        schema_path: "docs/agent-tooling/schemas/ownership-diff.schema.json",
        example_path: "examples/agent/protocol_ownership_diff.json",
        description: "What got worse or better between two ownership reports, for each function with the reason and the place.",
    },
    PhaseSchemaContract {
        phase: "behavior_diff",
        schema_path: "docs/agent-tooling/schemas/behavior-diff.schema.json",
        example_path: "examples/agent/protocol_behavior_diff.json",
        description: "Which functions return something else in the new version, each with the shortest arguments that show it.",
    },
    PhaseSchemaContract {
        phase: "review",
        schema_path: "docs/agent-tooling/schemas/review.schema.json",
        example_path: "examples/agent/protocol_review.json",
        description: "What a change does to contracts, tests, callers and authority, with one verdict and an id for each finding.",
    },
    PhaseSchemaContract {
        phase: "build",
        schema_path: "docs/agent-tooling/schemas/build-response.schema.json",
        example_path: "examples/agent/protocol_build.json",
        description:
            "Daemon `build` method result payload with cache/artifact metadata and diagnostics.",
    },
    PhaseSchemaContract {
        phase: "fix",
        schema_path: "docs/agent-tooling/schemas/fix-response.schema.json",
        example_path: "examples/agent/protocol_fix.json",
        description: "Deterministic autofix planning/application protocol envelope.",
    },
    PhaseSchemaContract {
        phase: "testgen",
        schema_path: "docs/agent-tooling/schemas/testgen-response.schema.json",
        example_path: "examples/agent/protocol_testgen.json",
        description: "Deterministic test-generation response with previewed or materialized harness artifacts.",
    },
    PhaseSchemaContract {
        phase: "session",
        schema_path: "docs/agent-tooling/schemas/session-response.schema.json",
        example_path: "examples/agent/protocol_session.json",
        description: "Collaboration requests and results for the session registry, lease management, review, publication and handover.",
    },
    PhaseSchemaContract {
        phase: "patch",
        schema_path: "docs/agent-tooling/schemas/patch-response.schema.json",
        example_path: "examples/agent/protocol_patch.json",
        description: "Deterministic structured patch preview/apply response with edits, previews, and conflicts.",
    },
    PhaseSchemaContract {
        phase: "validate-call",
        schema_path: "docs/agent-tooling/schemas/validate-call-response.schema.json",
        example_path: "examples/agent/protocol_validate_call.json",
        description: "Deterministic validate-call response for callable existence, arity, and type compatibility checks.",
    },
    PhaseSchemaContract {
        phase: "validate-type",
        schema_path: "docs/agent-tooling/schemas/validate-type-response.schema.json",
        example_path: "examples/agent/protocol_validate_type.json",
        description: "Deterministic validate-type response for type-expression parsing and symbol resolution checks.",
    },
    PhaseSchemaContract {
        phase: "suggest",
        schema_path: "docs/agent-tooling/schemas/suggest-response.schema.json",
        example_path: "examples/agent/protocol_suggest.json",
        description: "Deterministic ranked partial-symbol suggestion response for fast hallucination-prevention workflows.",
    },
    PhaseSchemaContract {
        phase: "context",
        schema_path: "docs/agent-tooling/schemas/context-response.schema.json",
        example_path: "examples/agent/protocol_context.json",
        description: "Deterministic focused context-window response with ranked dependencies, callers, contracts, and related tests.",
    },
    PhaseSchemaContract {
        phase: "query",
        schema_path: "docs/agent-tooling/schemas/query-response.schema.json",
        example_path: "examples/agent/protocol_query.json",
        description: "Deterministic semantic symbol-query response with filter validation and ranked symbol matches.",
    },
    PhaseSchemaContract {
        phase: "symbols",
        schema_path: "docs/agent-tooling/schemas/symbols-response.schema.json",
        example_path: "examples/agent/protocol_symbols.json",
        description: "Deterministic workspace symbol index export for agent retrieval and discovery.",
    },
];

pub static SURFACE_SCHEMA_CONTRACTS: &[SurfaceSchemaContract] = &[
    SurfaceSchemaContract {
        surface: "cli.ast --json",
        schema_path: "docs/agent-tooling/schemas/ast-response.schema.json",
        description: "Typed AST/IR metadata envelope emitted by `liyana ast --json`.",
    },
    SurfaceSchemaContract {
        surface: "cli.check --json",
        schema_path: "docs/diagnostics.schema.json",
        description: "Raw diagnostics array emitted by `liyana check --json`.",
    },
    SurfaceSchemaContract {
        surface: "cli.check --report-shares --json",
        schema_path: "docs/agent-tooling/schemas/check-response.schema.json",
        description: "Check result with the places where a value gets a second owner.",
    },
    SurfaceSchemaContract {
        surface: "cli.check --show-panics --json",
        schema_path: "docs/agent-tooling/schemas/check-response.schema.json",
        description: "Check result with what running each function without effects has shown.",
    },
    SurfaceSchemaContract {
        surface: "cli.check --report-ownership --json",
        schema_path: "docs/agent-tooling/schemas/ownership-report.schema.json",
        description: "What each function can cost, in a form that is equal for the same program in another folder.",
    },
    SurfaceSchemaContract {
        surface: "cli.check --show-checks --json",
        schema_path: "docs/agent-tooling/schemas/checks-report.schema.json",
        description: "The places that can stop a program, and what the compiler proves about them.",
    },
    SurfaceSchemaContract {
        surface: "cli.check --trust --json",
        schema_path: "docs/agent-tooling/schemas/trust-report.schema.json",
        description: "What a program believes without a proof, in a form that is equal for the same program in another folder.",
    },
    SurfaceSchemaContract {
        surface: "cli.diff --ownership --json",
        schema_path: "docs/agent-tooling/schemas/ownership-diff.schema.json",
        description: "Comparison of two saved ownership reports; with `ok: false` nothing was compared.",
    },
    SurfaceSchemaContract {
        surface: "cli.diff --behavior --json",
        schema_path: "docs/agent-tooling/schemas/behavior-diff.schema.json",
        description: "Results of the changed functions in two versions; with `ok: false` a version has errors and nothing was compared.",
    },
    SurfaceSchemaContract {
        surface: "cli.review --json",
        schema_path: "docs/agent-tooling/schemas/review.schema.json",
        description: "Review of a change against a commit; the verdict `incomplete` says that a check has no answer.",
    },
    SurfaceSchemaContract {
        surface: "cli.context --json",
        schema_path: "docs/agent-tooling/schemas/context-response.schema.json",
        description: "Context-window response emitted by `liyana context --json`.",
    },
    SurfaceSchemaContract {
        surface: "cli.diag --json",
        schema_path: "docs/diagnostics.schema.json",
        description: "Raw diagnostics array emitted by `liyana diag --json`.",
    },
    SurfaceSchemaContract {
        surface: "cli.diag apply-fixes --json",
        schema_path: "docs/agent-tooling/schemas/fix-response.schema.json",
        description: "Autofix envelope emitted by `liyana diag apply-fixes --json`.",
    },
    SurfaceSchemaContract {
        surface: "cli.patch --json",
        schema_path: "docs/agent-tooling/schemas/patch-response.schema.json",
        description: "Patch preview/apply envelope emitted by `liyana patch --json`.",
    },
    SurfaceSchemaContract {
        surface: "cli.query --json",
        schema_path: "docs/agent-tooling/schemas/query-response.schema.json",
        description: "Semantic query envelope emitted by `liyana query --json`.",
    },
    SurfaceSchemaContract {
        surface: "cli.session --json",
        schema_path: "docs/agent-tooling/schemas/session-response.schema.json",
        description: "Session/lock/conflict/merge envelope emitted by `liyana session ... --json`.",
    },
    SurfaceSchemaContract {
        surface: "cli.suggest --json",
        schema_path: "docs/agent-tooling/schemas/suggest-response.schema.json",
        description: "Suggestion envelope emitted by `liyana suggest --json`.",
    },
    SurfaceSchemaContract {
        surface: "cli.symbols --json",
        schema_path: "docs/agent-tooling/schemas/symbols-response.schema.json",
        description: "Workspace symbol index envelope emitted by `liyana symbols --json`.",
    },
    SurfaceSchemaContract {
        surface: "cli.testgen --json",
        schema_path: "docs/agent-tooling/schemas/testgen-response.schema.json",
        description: "Test generation envelope emitted by `liyana testgen --json`.",
    },
    SurfaceSchemaContract {
        surface: "cli.validate-call",
        schema_path: "docs/agent-tooling/schemas/validate-call-response.schema.json",
        description: "Validate-call envelope emitted by `liyana validate-call`.",
    },
    SurfaceSchemaContract {
        surface: "cli.validate-type",
        schema_path: "docs/agent-tooling/schemas/validate-type-response.schema.json",
        description: "Validate-type envelope emitted by `liyana validate-type`.",
    },
    SurfaceSchemaContract {
        surface: "daemon.build",
        schema_path: "docs/agent-tooling/schemas/build-response.schema.json",
        description: "JSON-RPC `result` payload for daemon method `build`.",
    },
    SurfaceSchemaContract {
        surface: "daemon.check",
        schema_path: "docs/agent-tooling/schemas/check-response.schema.json",
        description: "JSON-RPC `result` payload for daemon method `check`.",
    },
    SurfaceSchemaContract {
        surface: "daemon.parse",
        schema_path: "docs/agent-tooling/schemas/parse-response.schema.json",
        description: "JSON-RPC `result` payload for daemon method `parse`.",
    },
];

/// The schemas of the versions after 1.0, by phase.
pub static NEWER_SCHEMAS: &[(&str, &str, &str)] = &[
    (
        "session",
        "1.2",
        "docs/agent-tooling/schemas/session-response-1.2.schema.json",
    ),
    (
        "context",
        "1.1",
        "docs/agent-tooling/schemas/context-response-1.1.schema.json",
    ),
    (
        "context",
        "1.2",
        "docs/agent-tooling/schemas/context-response-1.2.schema.json",
    ),
    (
        "patch",
        "1.1",
        "docs/agent-tooling/schemas/patch-response-1.1.schema.json",
    ),
    (
        "query",
        "1.2",
        "docs/agent-tooling/schemas/query-response-1.2.schema.json",
    ),
];

/// The version of a `--protocol` flag: the newest one that the caller can read.
pub fn parse_protocol_flag(raw: &str) -> Result<&'static str, String> {
    let supported = CLI_JSON_PROTOCOL_SUPPORTED_VERSIONS.join(", ");
    let (version, _) = negotiate_protocol_version(&[raw.trim().to_string()]);
    version.ok_or_else(|| format!("this `liyana` has the versions {supported}"))
}

pub fn contract_json(requested_versions: &[String]) -> Value {
    let requested_versions = requested_versions
        .iter()
        .map(|raw| raw.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>();
    let (selected_version, invalid_requested_versions) =
        negotiate_protocol_version(&requested_versions);

    let mut schemas = BTreeMap::new();
    let mut examples = BTreeMap::new();
    for schema in PHASE_SCHEMA_CONTRACTS {
        let mut entry = serde_json::json!({
            "path": schema.schema_path,
            "description": schema.description
        });
        let newer = NEWER_SCHEMAS.iter().filter(|it| it.0 == schema.phase);
        let newer: BTreeMap<_, _> = newer.map(|(_, version, path)| (version, path)).collect();
        if !newer.is_empty() {
            entry["newer_versions"] = serde_json::json!(newer);
        }
        schemas.insert(schema.phase, entry);
        examples.insert(schema.phase, schema.example_path);
    }
    let surface_schemas = SURFACE_SCHEMA_CONTRACTS
        .iter()
        .map(|surface| {
            serde_json::json!({
                "surface": surface.surface,
                "path": surface.schema_path,
                "description": surface.description
            })
        })
        .collect::<Vec<_>>();

    serde_json::json!({
        "version": CLI_CONTRACT_VERSION,
        "command": { "name": CLI_NAME, "former_names": CLI_FORMER_NAMES },
        "exit_codes": {
            EXIT_OK.to_string(): "success",
            EXIT_DIAGNOSTIC_ERROR.to_string(): "diagnostic or runtime failure",
            EXIT_USAGE_ERROR.to_string(): "command-line usage error",
            EXIT_INTERNAL_ERROR.to_string(): "internal/tooling failure"
        },
        "protocol": {
            "name": CLI_JSON_PROTOCOL_NAME,
            "current_version": CLI_JSON_PROTOCOL_CURRENT_VERSION,
            "supported_versions": CLI_JSON_PROTOCOL_SUPPORTED_VERSIONS,
            "requested_versions": requested_versions,
            "selected_version": selected_version,
            "compatible": selected_version.is_some(),
            "invalid_requested_versions": invalid_requested_versions,
            "compatibility": {
                "rule": "same-major-and-server-version<=requested-version",
                "guarantee": "schema contracts are backward compatible within the same major protocol version"
            }
        },
        "schemas": schemas,
        "surface_schemas": surface_schemas,
        "examples": examples,
        "commands": COMMAND_CONTRACTS,
        "policy": "breaking CLI changes require a versioned migration process"
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct ProtocolVersion {
    major: u32,
    minor: u32,
    patch: u32,
}

fn parse_protocol_version(raw: &str) -> Option<ProtocolVersion> {
    let pieces = raw.split('.').collect::<Vec<_>>();
    if pieces.len() < 2 || pieces.len() > 3 {
        return None;
    }
    let major = pieces[0].parse::<u32>().ok()?;
    let minor = pieces[1].parse::<u32>().ok()?;
    let patch = if pieces.len() == 3 {
        pieces[2].parse::<u32>().ok()?
    } else {
        0
    };
    Some(ProtocolVersion {
        major,
        minor,
        patch,
    })
}

pub fn negotiate_protocol_version(requested: &[String]) -> (Option<&'static str>, Vec<String>) {
    if requested.is_empty() {
        return (Some(CLI_JSON_PROTOCOL_DEFAULT_VERSION), Vec::new());
    }

    let supported = CLI_JSON_PROTOCOL_SUPPORTED_VERSIONS
        .iter()
        .filter_map(|raw| parse_protocol_version(raw).map(|v| (*raw, v)))
        .collect::<Vec<_>>();

    let mut best: Option<(&'static str, ProtocolVersion)> = None;
    let mut invalid = Vec::new();
    for raw in requested {
        let Some(requested_version) = parse_protocol_version(raw) else {
            invalid.push(raw.clone());
            continue;
        };

        for (supported_raw, supported_version) in &supported {
            if supported_version.major != requested_version.major {
                continue;
            }
            if *supported_version > requested_version {
                continue;
            }
            match best {
                Some((_, current)) if current >= *supported_version => {}
                _ => best = Some((*supported_raw, *supported_version)),
            }
        }
    }

    (best.map(|(raw, _)| raw), invalid)
}

#[cfg(test)]
mod tests {
    use super::{
        contract_json, negotiate_protocol_version, parse_protocol_flag, COMMAND_CONTRACTS,
        PHASE_SCHEMA_CONTRACTS, SURFACE_SCHEMA_CONTRACTS,
    };

    #[test]
    fn contracts_are_sorted_and_unique() {
        let mut names = COMMAND_CONTRACTS.iter().map(|c| c.name).collect::<Vec<_>>();
        let mut sorted = names.clone();
        sorted.sort();
        sorted.dedup();
        names.sort();
        assert_eq!(names, sorted, "command contract names must be unique");
    }

    #[test]
    fn contract_json_contains_expected_shape() {
        let value = contract_json(&[]);
        let check_schema = PHASE_SCHEMA_CONTRACTS
            .iter()
            .find(|schema| schema.phase == "check")
            .expect("check schema contract");
        assert_eq!(value["version"], "1.0");
        assert_eq!(value["command"]["name"], "liyana");
        assert_eq!(value["command"]["former_names"], serde_json::json!(["aic"]));
        assert!(value["commands"].is_array());
        assert!(value["exit_codes"].is_object());
        assert_eq!(value["protocol"]["name"], "aic-compiler-json");
        assert_eq!(value["protocol"]["selected_version"], "1.0");
        assert!(value["schemas"].is_object());
        assert_eq!(value["schemas"]["check"]["path"], check_schema.schema_path);
        assert_eq!(value["examples"]["check"], check_schema.example_path);
        assert!(value["surface_schemas"].is_array());
    }

    #[test]
    fn surface_schema_contracts_are_unique_and_sorted() {
        let mut surfaces = SURFACE_SCHEMA_CONTRACTS
            .iter()
            .map(|entry| entry.surface)
            .collect::<Vec<_>>();
        let mut sorted = surfaces.clone();
        sorted.sort();
        sorted.dedup();
        surfaces.sort();
        assert_eq!(surfaces, sorted, "surface schema contracts must be unique");
    }

    #[test]
    fn negotiation_accepts_compatible_minor() {
        let requested = vec!["1.4".to_string(), "1.2.3".to_string()];
        let (selected, invalid) = negotiate_protocol_version(&requested);
        assert_eq!(selected, Some("1.2"));
        assert!(invalid.is_empty());
    }

    #[test]
    fn negotiation_rejects_incompatible_major() {
        let requested = vec!["2.0".to_string()];
        let (selected, invalid) = negotiate_protocol_version(&requested);
        assert_eq!(selected, None);
        assert!(invalid.is_empty());
    }

    #[test]
    fn a_protocol_flag_gives_the_newest_version_that_the_caller_can_read() {
        assert_eq!(parse_protocol_flag("1.0"), Ok("1.0"));
        assert_eq!(parse_protocol_flag("1.1"), Ok("1.1"));
        assert_eq!(parse_protocol_flag("1.2"), Ok("1.2"));
        assert_eq!(parse_protocol_flag("1.7"), Ok("1.2"));
        for wrong in ["2.0", "0.9", "new", ""] {
            assert!(parse_protocol_flag(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn negotiation_reports_invalid_versions() {
        let requested = vec!["abc".to_string(), "1".to_string(), "1.0".to_string()];
        let (selected, invalid) = negotiate_protocol_version(&requested);
        assert_eq!(selected, Some("1.0"));
        assert_eq!(invalid, vec!["abc".to_string(), "1".to_string()]);
    }
}
