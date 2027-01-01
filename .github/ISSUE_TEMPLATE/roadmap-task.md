---
name: Language roadmap task
about: For maintainers. A child issue of the language production-readiness roadmap (#420)
title: "[EPIC-Tn] "
labels: []
---

Epic: #
Roadmap: #420

## Implementation Order

- Global roadmap position:
- Within epic:
- Depends on:
- Estimated effort:

## Problem

## Scope

## Acceptance Criteria

- [ ]

## Two Compilers

Implement this issue in the Rust compiler, std and runtime. Where the ledger says `equal` for a Rust file that you change, change its partner in `compiler/liyanac/` in the same commit (`docs/selfhost/port-plan.md`).

## Definition of Done (repository policy, see AGENTS.md)

- [ ] All scope items and acceptance criteria are fully implemented in code (no stub, dummy, TODO, placeholder or fake success path).
- [ ] Changed components compile; `liyana check` and `liyana build` agree for every new test program.
- [ ] Unit tests cover the change, including edge cases and failure paths; existing tests still pass.
- [ ] `make ci` passes locally, plus targeted tests for the changed subsystem.
- [ ] User-facing docs (`docs/reference/*`, `docs/errors/catalog.md`, `README.md` where relevant) and AI-agent docs are updated.
- [ ] An example is added or updated under `examples/` when applicable and passes `make examples-check` / `make examples-run`.
- [ ] `rg -n "TODO|dummy|stub|unimplemented|panic\(\"todo|FIXME" <touched paths>` is clean.
- [ ] Changes are committed and pushed; this issue is updated with evidence (commit hash, tests run, docs/examples) before it is closed.
