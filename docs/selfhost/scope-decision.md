# Self-Host Compiler Scope Decision

*For the maintainer of AICore.*

Status: Replaced on 2026-12-26 by [The Way To A Self-Hosted Compiler](port-decision.md) (`#563`)

The frozen compiler and its gates are removed since 2026-12-30 (`#672`). This page stays because issues name it. The decision of `#447` (2026-10-11) in short:

- The self-host compiler in `compiler/aic/` is frozen as a bootstrap demonstrator. The Rust compiler is the only compiler for programs.
- Language issues do not change the frozen compiler. The evidence of an issue has the line "Self-host" of [the plan of the port](port-plan.md#evidence-in-an-issue).
- `make selfhost-frozen-check`, `make test-selfhost` and `make selfhost-retirement-audit` stay green.

All of this was valid until the removal. The full text is in the new record: [the frozen subset](port-decision.md#the-frozen-feature-subset) and [the rules for each issue](port-decision.md#rules-for-each-roadmap-issue).
