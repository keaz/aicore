# Agent Tooling Docs (AG-T6)

*For AI agents that write Liyana programs.*

Machine-first reference for agent-native, IR-first compiler, diagnostic, and editor integration.

## Versioned protocol

- Protocol contract: [protocol-v1.md](protocol-v1.md)
- Schemas:
  - [parse-response.schema.json](schemas/parse-response.schema.json)
  - [ast-response.schema.json](schemas/ast-response.schema.json)
- [check-response.schema.json](schemas/check-response.schema.json)
- [build-response.schema.json](schemas/build-response.schema.json)
- [fix-response.schema.json](schemas/fix-response.schema.json)
- [testgen-response.schema.json](schemas/testgen-response.schema.json)
- [session-response.schema.json](schemas/session-response.schema.json), [1.2 responses](schemas/session-response-1.2.schema.json) and [1.2 plans](schemas/session-plan-1.2.schema.json)
- [patch-response.schema.json](schemas/patch-response.schema.json), [patch-response-1.1.schema.json](schemas/patch-response-1.1.schema.json)
- [validate-call-response.schema.json](schemas/validate-call-response.schema.json)
- [validate-type-response.schema.json](schemas/validate-type-response.schema.json)
- [suggest-response.schema.json](schemas/suggest-response.schema.json)
- [context-response.schema.json](schemas/context-response.schema.json), [context-response-1.1.schema.json](schemas/context-response-1.1.schema.json)
- [query-response.schema.json](schemas/query-response.schema.json)
- [symbols-response.schema.json](schemas/symbols-response.schema.json)
- Patch authoring schema: [patch-request.schema.json](schemas/patch-request.schema.json), [patch-request-1.1.schema.json](schemas/patch-request-1.1.schema.json)
- Report of `liyana check --report-ownership`: [ownership-report.schema.json](schemas/ownership-report.schema.json), see [The Ownership Report](ownership-report.md)
- Report of `liyana check --show-checks`: [checks-report.schema.json](schemas/checks-report.schema.json), see [the places that can stop a program](../reference/contracts.md#the-places-that-can-stop-a-program)
- Report of `liyana check --trust`: [trust-report.schema.json](schemas/trust-report.schema.json), see [what a program believes](../reference/contracts.md#what-a-program-believes-without-a-proof)
- Comparison of `liyana diff --ownership`: [ownership-diff.schema.json](schemas/ownership-diff.schema.json), see [Compare two ownership reports](commands/liyana-diff.md#compare-two-ownership-reports)
- Comparison of `liyana diff --behavior`: [behavior-diff.schema.json](schemas/behavior-diff.schema.json), see [Compare the results of functions](commands/liyana-diff.md#compare-the-results-of-functions)
- Report of `liyana review`: [review.schema.json](schemas/review.schema.json), see [the guide](commands/liyana-review.md)
- Report of `liyana run --count-memory`: [memory-counts.schema.json](schemas/memory-counts.schema.json), see [Counts of Memory Operations](../reference/memory-counts.md)
- [`docs/diagnostics.schema.json`](../diagnostics.schema.json) (shared raw `liyana check --json` / `liyana diag --json` diagnostics array)

Canonical surface note:

- `check-response.schema.json` and `build-response.schema.json` apply to daemon JSON-RPC `check`/`build` `result` payloads.
- CLI `liyana check --json` / `liyana diag --json` use `docs/diagnostics.schema.json`.

Diagnostic transport note:

- `diagnostics[*].reasoning` is optional and versioned by `reasoning.schema_version`.
- When the field is absent, treat that as the stable fallback for unsupported diagnostic families.

## Tooling workflows

- [Choose and install Liyana skills for Codex and Claude Code](../../skills/README.md)
- [Install, inspect, upgrade and remove a managed checkout](managed-checkout-setup.md)
- [Use the Liyana MCP server and review changes from private drafts](managed-checkout.md)
- [Reproduce contention and measure publication latency](managed-checkout-load.md)
- [Compare offline results, local Codex and live Claude Code trials](managed-checkout-qualification.md)
- [Coordinate changes, publish a reviewed plan and resume after a lost reply](sessions.md)

- LSP capabilities and examples: [`examples/agent/lsp_workflow.json`](../../examples/agent/lsp_workflow.json)
- Incremental daemon behavior/troubleshooting: [incremental-daemon.md](incremental-daemon.md)
- Agent cookbook end-to-end loops: [`docs/agent-recipes/`](../agent-recipes/)

## Agent-first playbooks

- Language feature guidance (when/how to use each implemented feature):
  - [language-feature-playbook.md](language-feature-playbook.md)
- Full CLI command decision playbook:
  - [liyana-command-playbook.md](liyana-command-playbook.md)
- Scaffold command guide with exact command/output pairs:
  - [scaffold-guide.md](scaffold-guide.md)
- Patch authoring guide:
  - [patch-authoring.md](patch-authoring.md)
- Deep command guides:
  - [commands/liyana-init.md](commands/liyana-init.md)
  - [commands/liyana-lsp.md](commands/liyana-lsp.md)
  - [commands/liyana-diff.md](commands/liyana-diff.md)
  - [commands/liyana-review.md](commands/liyana-review.md)
  - [commands/liyana-fmt.md](commands/liyana-fmt.md)
- What a function costs, for agents and tools:
  - [ownership-report.md](ownership-report.md)

## Core commands

- `liyana contract --json`
- `liyana ast --json <path>`
- `liyana check <path> --json`
- `liyana context --for function <name> --depth <n> --limit <n> --project examples/e7/context_query --json`
- `liyana query --kind function --name 'validate*' --module demo.search --has-contract --project examples/e7/symbol_query --json`
- `liyana context --for function sell_all --project examples/e7/ownership_patch --ownership --json`
- `liyana symbols --project examples/e7/symbol_query --json`
- `liyana scaffold fn process_user --param u:User --return 'Result[Int, AppError]' --effect io --capability io --requires 'u.age >= 0' --ensures 'true'`
- `liyana validate-call <target> --arg <type> --project .`
- `liyana validate-type <type_expr> --project .`
- `liyana suggest --partial <text> --project . --limit <n>`
- `liyana synthesize --from spec <name> --project . --json`
- `liyana testgen --strategy boundary --for function <name> --project . --json`
- `liyana checkpoint diff <checkpoint> [--to <checkpoint>] --project . --json`
- Validate a plan in memory with `liyana session merge`. [Run the collaboration walkthrough in a disposable project](protocol-v1.md#collaboration-session-workflow-ag-t8).
- `liyana patch --preview patches/valid_patch.json --project examples/e7/patch_protocol --json`
- `liyana diag apply-fixes <path> --dry-run --json`
- `liyana lsp`
- `liyana daemon`

Fast-path budget for hallucination-prevention commands:

- `liyana validate-call`, `liyana validate-type`, and `liyana suggest --partial` are front-end-only checks.
- They may parse, resolve, consult the symbol index, and rank candidates.
- They must not trigger codegen, execution, artifact writes, or daemon/session mutation.

## Validation gates

- Schema and fixture validation: `tests/agent_protocol_tests.rs`
- Recipe docs-as-tests: `tests/agent_recipe_tests.rs`
- LSP/autofix/daemon integration tests: `tests/lsp_smoke_tests.rs`, `tests/e7_cli_tests.rs`

## Docs Validation Checklist

Before merging command/feature documentation updates:

1. Confirm command surface against `src/main.rs` and `docs/cli-contract.md`.
2. Validate diagnostic references against `docs/errors/catalog.md`.
3. Ensure README and `docs/agent-tooling/README.md` link to any new agent docs.
4. Verify examples/command snippets use current flag shapes (`liyana <command> --help`).
5. Keep guaranteed behavior in `docs/reference/*`, and plans in the issues.

## Maintainer notes

The notes below are for release and epic maintenance. Most contributors can ignore them.

Development note: this project has been developed mainly using **GPT-5.3-Codex** as the primary implementation agent.

### Epic #62 proof-of-completion checklist (open)

Use this checklist when preparing closure evidence for epic `#62`. Keep the epic open until every item below is complete and evidenced.

- [ ] Protocol docs + schemas match implemented behavior: `docs/agent-tooling/protocol-v1.md`, `docs/agent-tooling/schemas/parse-response.schema.json`, `docs/agent-tooling/schemas/ast-response.schema.json`, `docs/agent-tooling/schemas/check-response.schema.json`, `docs/agent-tooling/schemas/build-response.schema.json`, `docs/agent-tooling/schemas/fix-response.schema.json`, `docs/agent-tooling/schemas/testgen-response.schema.json`, `docs/agent-tooling/schemas/session-response.schema.json`, `docs/agent-tooling/schemas/patch-response.schema.json`, `docs/agent-tooling/schemas/patch-request.schema.json`, `docs/agent-tooling/schemas/validate-call-response.schema.json`, `docs/agent-tooling/schemas/validate-type-response.schema.json`, `docs/agent-tooling/schemas/suggest-response.schema.json`, `docs/agent-tooling/schemas/context-response.schema.json`, `docs/agent-tooling/schemas/query-response.schema.json`, `docs/agent-tooling/schemas/symbols-response.schema.json`
- [ ] Daemon docs reflect current incremental behavior and troubleshooting: `docs/agent-tooling/incremental-daemon.md`
- [ ] LSP workflow example is current and runnable: `examples/agent/lsp_workflow.json`
- [ ] Agent recipes are current for end-to-end loops: `docs/agent-recipes/`
- [ ] Test gate run: `make test-e7`
- [ ] Relevant test files are green: `tests/agent_protocol_tests.rs`, `tests/agent_recipe_tests.rs`, `tests/lsp_smoke_tests.rs`, `tests/e7_cli_tests.rs`
- [ ] Epic closure comment contains evidence: commit hash, commands run (`make test-e7`), and touched docs/examples/tests
