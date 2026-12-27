# Self-Host Compiler Scope Decision

*For the maintainer of AICore.*

Status: Replaced on 2026-12-26 by [The Way To A Self-Hosted Compiler](port-decision.md) (`#563`)

This page stays because issues, code comments and gates name it. The decision of `#447` (2026-10-11) in short:

- The self-host compiler in `compiler/aic/` is frozen as a bootstrap demonstrator. The Rust compiler is the only compiler for programs.
- Language issues change the Rust compiler only. The evidence of an issue says "Self-host: not required (frozen, see `docs/selfhost/scope-decision.md`)".
- `make selfhost-frozen-check`, `make test-selfhost` and `make selfhost-retirement-audit` stay green.

All of this is still valid. The full text is in the new record: [the frozen subset](port-decision.md#the-frozen-feature-subset) and [the rules for each issue](port-decision.md#rules-for-each-roadmap-issue).
