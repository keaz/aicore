# Self-Host Conformance Coverage

*For the maintainer of AICore.*

This page is for the maintainers of the gates. The self-host compiler is a frozen [demonstrator](README.md), and no compiler for user programs. 

The manifest for the comparison with the Rust compiler is `tests/selfhost/rust_vs_selfhost_manifest.json`.

The machine-readable coverage map is `tests/selfhost/conformance_coverage.json`. Every manifest case must appear in at least one coverage area, and every required core-language area must have at least one case.

## Coverage Areas

| Area | Scope |
| --- | --- |
| `parser_syntax` | Modules, imports, declarations, intrinsic syntax, expressions, statements, blocks, and parser recovery diagnostics. |
| `resolver_visibility` | Module/import resolution, namespaces, missing symbols, visibility-shaped examples, and deterministic symbol surfaces. |
| `semantics_generics_traits` | Generic arity, trait bounds, trait/impl discovery, trait dispatch, and generic instantiation metadata. |
| `typecheck_core` | Primitive operators, calls, named arguments, variant payloads, match guards, exhaustiveness, loops, vectors, and return typing. |
| `effects_capabilities_contracts` | Declared effects, capability authority, static contracts, effectful contract rejection, and async signatures. |
| `borrow_resource` | Move/use tracking, branch reinitialization, borrow/resource diagnostics, and terminal resource protocol reuse. |
| `ir_lowering` | Canonical self-host IR JSON for accepted core-language forms. |
| `backend_build_run` | Backend build/run materialization for representative executable self-host cases. |
| `deterministic_output` | Stable comparison modes for artifacts, self-host IR JSON, and primary diagnostic codes. |

## Case Policy

Each manifest entry must be a real executable parity comparison against the Rust reference compiler and `aic_selfhost`.

Positive cases use `check` and `ir-json` when the case is intended to prove front-end and IR parity. Build/run cases use `artifact-exists`: they compare that both compilers write a program, and not the bytes of the program.

Negative cases use `diagnostic-code` only when both compilers intentionally fail and agree on the primary diagnostic code. Do not add a case that expects a failure for a program that is right. The cases show only what the frozen compiler can do.

Cases normally use the parity harness default timeout. A case may define `timeout` for all of its actions or `timeouts` for action-specific overrides when a real compiler-source execution is intentionally heavier. Keep those overrides bounded, documented by the case name and manifest context, and prefer action-specific values such as the smoke suite's `source_diagnostics_check` `run` timeout.

## Update Workflow

New features of the language do not get a case, because the compiler is frozen ([rules](port-decision.md#rules-for-each-roadmap-issue)). When a correction changes what the frozen compiler accepts:

1. Add or update at least one positive case when the feature should compile.
2. Add or update at least one negative case for the stable diagnostic behavior.
3. Add the case name to `tests/selfhost/conformance_coverage.json`.
4. Run `python3 scripts/selfhost/parity.py --manifest tests/selfhost/rust_vs_selfhost_manifest.json --list`.
5. Run `make selfhost-parity-candidate`.
6. Run `cargo test --locked --test selfhost_parity_tests`.

The conformance suite is part of `make test-selfhost`. Missing coverage-map entries, duplicate case names, unsupported comparison modes, or non-existent source paths must fail locally before issue closure.
