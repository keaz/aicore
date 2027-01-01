# Agent Cookbook (AG-T5)

*For AI agents that write Liyana programs.*

This directory defines reproducible autonomous workflows for common development loops:

- feature delivery (`feature-loop.md`)
- bugfix/autofix (`bugfix-loop.md`)
- deterministic refactor (`refactor-loop.md`)
- diagnostics triage (`diagnostics-loop.md`)
- secure Postgres TLS/SCRAM replay (`secure-postgres-tls-scram-loop.md`)
- memory and ownership rules for writing code (`memory-ownership.md`): what moves, what a call does with a value, how to fix `E1277`. It is a guide, not a loop: its programs are compiled by `tests/doc_code_blocks_tests.rs`

Each loop recipe contains:

- protocol fixture references
- explicit fallback behavior
- executable docs-test commands between:
  - `<!-- docs-test:start -->`
  - `<!-- docs-test:end -->`

Docs-as-tests coverage is enforced by `tests/agent_recipe_tests.rs` and run in CI.
