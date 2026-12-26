# Documentation Index

Start here if you want the shortest path to the right docs.

## Paths

- Build and install `aic` on your computer: [local machine setup](local-machine-setup.md)
- Take part in the project: [how to contribute](../CONTRIBUTING.md)
- Work on the compiler: [contributing](contributing.md), [architecture](architecture.md)
- Project overview, setup and feature status: [README](../README.md) ([status matrix](../README.md#status))
- Language reference: [syntax](reference/syntax.md) and the full [grammar](grammar.ebnf), [types](reference/types.md), [expressions](reference/expressions.md), [statements](reference/statements.md), [pattern matching](reference/pattern-matching.md), [effects](reference/effects.md), [core traits](reference/core-traits.md), [maps and sets](reference/maps-and-sets.md), [JSON forms](reference/json.md) ([migration](json-migration.md)), [memory](reference/memory.md)
- Standard library and IO: [Std API index](std-api/index.md), [IO API reference](io-api-reference.md), [IO cookbook](io-cookbook.md)
- Runnable examples: [examples/README.md](../examples/README.md)
- Documentation examples and workflows: [docs/examples/README.md](examples/README.md)
- Test guidance and gates: [tests/README.md](../tests/README.md), [verification quality runbooks](verification-quality/README.md)
- Self-host compiler, a demonstrator and not for user programs: [what it can do](selfhost/README.md), [the way to a complete one](selfhost/port-decision.md), [selfhost/supported-operation-runbook.md](selfhost/supported-operation-runbook.md) for the maintainers of its gates
- Agent tooling: [agent-tooling/README.md](agent-tooling/README.md), [agent-recipes/README.md](agent-recipes/README.md)
- Runtime and operations: [IO runtime](io-runtime/README.md), [security ops](security-ops/README.md)
- Releases: [check and install a download](release/verify-download.md), [change log](../CHANGELOG.md), [support policy](release/lts-policy.md), [report a security problem](../SECURITY.md), [licenses](../COPYRIGHT.md)
- Architecture decision records: [ADR 0001: Memory model (hybrid reference counting)](adr/0001-memory-model.md), [ADR 0002: Ownership with inferred borrowing](adr/0002-ownership-memory-model.md), [ADR 0003: The `capabilities` clause and values that need none](adr/0003-capabilities.md), [ADR 0004: The cost model](adr/0004-cost-model.md), [ADR 0005: Language versions](adr/0005-language-versions.md) (proposed)

## What this tree contains

- `reference/` for language reference material
- `adr/` for architecture decision records
- `archive/` for the first brief of the project and early analysis documents, kept for history; they are out of date
- `agent-tooling/` for protocol and workflow docs
- `examples/` for workflow-oriented example docs
- `verification-quality/` for gate and release runbooks
- `selfhost/` for compiler self-hosting parity gates
- `io-runtime/` and `security-ops/` for operational guidance
