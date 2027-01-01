# Documentation Index

Find the part for you. The first line of a page outside of `reference/`, `std-api/`, `tutorial/` and `examples/` says who it is for.

- [I want to write programs](#i-want-to-write-programs)
- [I want to contribute](#i-want-to-contribute)
- [I am an AI agent, or I work with one](#i-am-an-ai-agent-or-i-work-with-one)
- [I maintain Liyana](#i-maintain-liyana)

## I want to write programs

- Start: [README](../README.md), [setup](local-machine-setup.md), [first project](first-project.md), [tutorial](tutorial/01-hello-world.md), [examples](../examples/README.md)
- What works today: [status matrix](../README.md#status). What comes next: [roadmap](roadmap.md)
- Rules of the language: [syntax](reference/syntax.md) and the full [grammar](grammar.ebnf), [types](reference/types.md), [expressions](reference/expressions.md), [integer arithmetic](reference/integer-arithmetic.md), [statements](reference/statements.md), [pattern matching](reference/pattern-matching.md), [modules](reference/modules.md), [generics](reference/generics.md), [core traits](reference/core-traits.md), [`dyn` objects](reference/dyn-trait-objects.md), [iterators](reference/iterators.md), [effects](reference/effects.md), [contracts](reference/contracts.md), [memory](reference/memory.md), [maps and sets](reference/maps-and-sets.md), [JSON forms](reference/json.md) ([migration](json-migration.md))
- What Liyana guarantees as a whole: [specification](spec.md)
- Standard library: [Std API index](std-api/index.md), [IO API reference](io-api-reference.md), [IO cookbook](io-cookbook.md), [IO runtime](io-runtime/README.md), [data and text](data-text/README.md)
- Tools: [CLI contract](cli-contract.md), [packages](package-workflow.md), [editors](ide-integration.md), [debugging](debugging.md), [workflows](examples/README.md)
- Errors: [catalog](errors/catalog.md), [list of the codes](diagnostic-codes.md)
- Releases: [check and install a download](release/verify-download.md), [from AICore to Liyana](upgrade-to-liyana.md), [change log](../CHANGELOG.md), [support policy](release/lts-policy.md), [report a security problem](../SECURITY.md), [licenses](../COPYRIGHT.md)

## I want to contribute

1. [README](../README.md): what Liyana is
2. [How to contribute](../CONTRIBUTING.md): what is welcome now, and the way to a pull request
3. [Setup](local-machine-setup.md): the tools and the first build
4. [Architecture](architecture.md): where each part of the compiler is
5. [Tests](contributing.md): build, change and test in detail
6. [Tutorial](tutorial/01-hello-world.md): learn the language
7. [Reference](reference/syntax.md): the rules of the language
8. [Language features only](prod-readiness/service-and-p2p-capability-boundary.md#the-rule): what belongs in a package

Decisions about the design are in `adr/`: [memory model](adr/0001-memory-model.md), [ownership](adr/0002-ownership-memory-model.md), [capabilities](adr/0003-capabilities.md), [cost model](adr/0004-cost-model.md), [language versions](adr/0005-language-versions.md), [secrets in memory](adr/0006-secrets.md), [the name Liyana](adr/0007-liyana-name.md).

## I am an AI agent, or I work with one

- [Commands and protocols](agent-tooling/README.md)
- [Recipes](agent-recipes/README.md), also for [input and output](agent-recipes/io.md), [REST services](agent-recipes/rest-services.md) and [capabilities](agent-recipes/capabilities.md)

## I maintain Liyana

- [Plans and the order of the work](prod-readiness/execution-plan.md)
- [Notes on the implementation](maintainer/ai-agent-implementation.md), with a page for each part of the compiler
- [Old names that are still there](maintainer/liyana-names.md) after the rename to Liyana
- [Tests and gates](../tests/README.md), [runbooks for quality](verification-quality/README.md), [release gates](maintainer/release-security-ops.md), [security runbooks](security-ops/README.md)
- The port of the compiler to Liyana: [start here](selfhost/README.md), [the decision](selfhost/port-decision.md), [the plan](selfhost/port-plan.md), [the result of the first part](selfhost/s1-result.md)

## Folders

| Folder | For | Content |
|---|---|---|
| `reference/`, `std-api/` | users | Rules of the language, functions of `std` |
| `tutorial/`, `examples/` | users | Lessons and workflows |
| `errors/`, `release/`, `data-text/`, `io-runtime/`, `runtime-performance/` | users | Error codes, downloads, guides for one subject |
| `adr/`, `verification-quality/` | contributors to the compiler | Decisions, tests and gates |
| `agent-tooling/`, `agent-recipes/`, `package-ecosystem/` | AI agents | Protocols, recipes |
| `maintainer/`, `prod-readiness/`, `selfhost/` | the maintainer | Notes, plans, the port of the compiler to Liyana |
| `security-ops/` | users and the maintainer | Sandbox, telemetry, migration; runbooks |
| `archive/` | the maintainer | Old pages, out of date |
