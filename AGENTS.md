# AGENTS.md

This file defines mandatory execution rules for autonomous agents working in this repository.

## Scope

- Applies to the entire repository.
- Applies to all epics and issues.

## Language Roadmap Work Queue

- Before you start a language roadmap issue (label `lang-prod-readiness`, tracking epic `#420`), read the head of `docs/prod-readiness/execution-plan.md`. It has the present state, the order of the work, the block of diagnostic codes of each issue, and how to land the work. The short public page is `docs/roadmap.md`.
- Claim an issue before you start: `help wanted` is free, `in-progress` or an assignee means that somebody works on it, and after 14 days without news an issue is free again. Add `in-progress` and a comment that names the branch. Remove the label when the work stops. `CONTRIBUTING.md` has the same rule for everybody.

## Non-Negotiable Rule: No Placeholder Completions

- Never mark an issue as Done if any part is still a stub, dummy, placeholder, TODO, or partial workaround.
- Never ship "fake" success paths (constant return values, no-op implementations, unreachable code pretending to be implemented).
- If implementation is partial, keep the issue open and explicitly report remaining work.

## Non-Negotiable Rule: Language Features Only

The language contains only language features. Nothing that belongs to a library goes into the compiler (`src/`), the C runtime, `std/` or the tools.

- A change may add a feature of the language, the compiler or the tools, or a basic part of `std`. A part of `std` is basic when the language itself needs it, or when a package cannot provide it because it needs the compiler, the runtime or the operating system, or when it is a data type that programs of every kind use.
- Everything else is a package: web frameworks and their annotations, HTTP and other application protocols, sessions, templates, database clients, pools, retry policies, configuration loaders, loggers, and clients for products and services.
- The compiler and the runtime never name a package, a framework or a product, and never generate code for one. The only exception is the table `REMOVED_MODULES` in `src/std_policy.rs`: it names the package that replaces a module that left `std`, for the text of an error.
- When a package cannot be written, find the general feature that is missing and add only that. The feature must be useful for packages that have nothing to do with the first one. The issue names the gap, not the library.
- An issue that adds a module to `std`, an attribute, an intrinsic function or a command says in its text why a package cannot do it.
- Examples and tests may show a protocol or a client. They stay in `examples/` and `tests/`.

Parts from before this rule are removed by #553, #554, #555 and #556. Fix defects in them, but do not extend them. The details are in `docs/prod-readiness/service-and-p2p-capability-boundary.md`.

## Two Compilers

The Rust compiler in `src/` is the reference. It is ported to AICore part by part, in `compiler/aicc/`. The plan is `docs/selfhost/port-plan.md`.

- Implement an issue of the language in the Rust compiler, `std` and the runtime.
- When the ledger says `equal` for a Rust file that you change, change its partner in `compiler/aicc/` in the same commit. The ledger is `docs/selfhost/port-ledger.json`.
- A new file in `src/` needs an entry in the ledger: `make port-ledger-check` names the command. After a change of a list that both compilers share, such as the diagnostic codes, run `make port-tables` and commit the result.
- Do not extend the frozen compiler in `compiler/aic/`. Keep `make selfhost-frozen-check` green.

## Issue Implementation Workflow (Required)

Use this sequence for every issue. Do not mark the issue as Done until all steps are complete:

1. Review the GitHub issue and confirm all Definition of Done (DoD) items and acceptance criteria are understood.
2. Implement the full scope in code so all issue acceptance criteria are actually met.
3. Compile/build the changed code successfully (no compile errors).
4. Add or update unit tests that cover the changed behavior, including edge cases and failure paths.
5. Run tests and confirm both new and existing tests pass.
6. Update documentation; add new documentation files when needed.
7. Add or update a working example for the implemented issue when feasible, and validate it runs.
8. Commit and push only the changes related to the issue.
9. Update the GitHub issue with implementation evidence and then set it to Done.

## Definition Of Done (Required Before Closing Any Issue)

An issue can be closed and moved to Done only when all of the following are true:

1. All issue DoD requirements and acceptance criteria are fully implemented in code (not just scaffolding).
2. No placeholder implementation remains in touched paths.
3. Code compiles/builds successfully for the changed components.
4. New unit tests are added/updated to cover behavior, including edge cases and negative/failure paths.
5. Both new and existing tests pass locally (`make ci` plus targeted tests).
6. Documentation is updated (user-facing docs, and the implementation notes in `docs/maintainer/ai-agent-implementation.md` when relevant); new docs are added when required.
7. Examples are added/updated (when applicable) and compile/run as expected.
8. Changes are committed and pushed.
9. GitHub issue is updated with implementation evidence (commit hash, tests run, docs/examples added) and then set to Done.

## Mandatory Verification Before Issue Closure

Run these checks at minimum:

- Build/compile verification for changed components (no compile errors)
- `make ci`
- Targeted tests for the changed subsystem(s)
- Example validation for changed behavior (`make examples-check` and/or `make examples-run` when applicable)

And verify no obvious placeholder markers were introduced in touched files:

- `rg -n "TODO|dummy|stub|unimplemented|panic\(\"todo|FIXME" <touched paths>`

## Rules For IO

For changes of the parts of `std` for input and output:

- All public API methods in `std/fs.aic` must have real behavior, not placeholders.
- Cross-platform limitations must be explicit and documented.
- Error paths must be intentional and test-covered.

## Status Update Policy

- "In Progress": active implementation, incomplete acceptance criteria.
- "Done": only after full DoD completion above.
- If partially implemented, add a progress comment and keep issue open.

## Quality Bar

- Prefer complete, correct implementations over broad but shallow changes.
- Do not optimize for board movement; optimize for production readiness.

## graphify

This project has a graphify knowledge graph at graphify-out/.

Rules:
- Before answering architecture or codebase questions, read graphify-out/GRAPH_REPORT.md for god nodes and community structure
- If graphify-out/wiki/index.md exists, navigate it instead of reading raw files
- For cross-module "how does X relate to Y" questions, prefer `graphify query "<question>"`, `graphify path "<A>" "<B>"`, or `graphify explain "<concept>"` over grep — these traverse the graph's EXTRACTED + INFERRED edges instead of scanning files
- After modifying code files in this session, run `graphify update .` to keep the graph current (AST-only, no API cost)
