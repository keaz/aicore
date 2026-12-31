# The Compiler In Liyana

*For the maintainer of Liyana.*

The Rust compiler in `src/` is the only compiler for programs, and every command of `liyana` uses it. It is ported to Liyana part by part. The new compiler is in `compiler/liyanac/`, and its program is `liyanac`. It has the lexer and the parser, with the commands `liyanac tokens` and `liyanac syntax`. No release has it.

- [The Way To A Self-Hosted Compiler](port-decision.md): the decision, the milestones, and when the port stops (`docs/selfhost/port-decision.md`)
- [The Plan Of The Port](port-plan.md): when each phase starts, the numbers of the gates, and what a change does that touches both compilers (`docs/selfhost/port-plan.md`)
- [The Result Of S1](s1-result.md): the speed and the memory of the lexer and the parser in Liyana, what the port found, and the decision to go on (`docs/selfhost/s1-result.md`)
- [The Forms Of The Results Between Two Parts](port-interfaces.md): what the two compilers write for the comparison, with a version for each form (`docs/selfhost/port-interfaces.md`)
- [The Ledger](port-ledger.json): the state of each Rust file (`docs/selfhost/port-ledger.json`). `make port-status` prints a summary.
- [The first texts of the issues](port-issues.md) of the port (`docs/selfhost/port-issues.md`)
- [The decision of 2026-10-11](scope-decision.md), which another one replaced (`docs/selfhost/scope-decision.md`)

## The First Compiler In Liyana

Until 30 December 2026, this repository had another compiler in Liyana, for a small part of the language. It could build itself and little else, so it was a demonstrator and never a choice for programs. The port does not use its code. `#672` removed it, together with its gates, its documents and the modes `selfhost`, `supported`, `default` and `experimental` of `liyana build --compiler-mode`. The history of git has all of it: `e9cb9db4` is the last commit with these files.
