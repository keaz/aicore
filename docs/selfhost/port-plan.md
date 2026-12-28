# The Plan Of The Port

*For the maintainer of AICore.*

Status: Accepted (2026-12-29)

Issue: `#660` (SELF-T1). Epic: `#659`.

This record completes [The Way To A Self-Hosted Compiler](port-decision.md). That record says what is ported, in which order, and when the port stops. This one says when each phase starts, where the new compiler is, which numbers a gate has, and what a change does that touches both compilers.

## Decisions Of The Owner

Decided on 2026-12-29:

| Question | Decision |
|---|---|
| When does the work start? | Phase A starts now, and phase B when phase A is done. Phases C to F wait for the tag `v1.0.0`. |
| Which numbers does a gate have? | At most 3.0 for S1, 2.0 for S2 to S4, and 1.5 for S5, for time and for peak memory. |
| Which commands are ported? | All commands of `aic`. |
| Where is the new compiler? | In `compiler/aicc/`. The program is `aicc`. |

[port-decision.md](port-decision.md) puts the whole port after version 1.0, because the language changes until then. Phase A changes tests, scripts and general features of the language, and phase B needs only the lexer and the parser. So these two do not wait. From phase C on, each change of the type checker goes into two compilers. So phase C waits for the tag.

## Words

- **Reference:** the Rust compiler in `src/`, the program `aic`.
- **Candidate:** the new compiler in AICore, in `compiler/aicc/`. Its program is `aicc` until it becomes `aic` (`#695`).
- **Frozen compiler:** the demonstrator in `compiler/aic/`. It is not the start of the candidate. It stays until `#672` removes it.
- **Corpus:** all inputs of the comparison (`#661`).
- **Equal:** the same bytes on standard output and standard error, and the same exit code, for one command and one entry of the corpus.
- **Ratchet list:** the list of pairs (command, entry of the corpus) that must be equal (`#662`). An issue adds pairs. No change removes a pair without a reason in the commit message.
- **Ledger:** the file that names the state of each Rust file: `not-started`, `in-work`, `equal`, `removed` or `stays-in-rust` (`#664`).

## Phases

| Phase | Milestone | Issues | Starts | Result |
|---|---|---|---|---|
| A | before S1 | `#660` to `#667` | now | The comparison works with a test compiler, and the known gaps are closed |
| B | S1 | `#668` to `#672` | when phase A is done | Lexer and parser are equal. Then the owner decides: continue or stop |
| C | S2 | `#673` to `#680` | after the tag `v1.0.0` and phase B with the decision "continue" | All diagnostics and the intermediate form are equal |
| D | S3 | `#681` to `#685` | after phase C | The LLVM text is equal, and built programs behave the same |
| E | S4 | `#686` to `#691` | after phase D | The candidate builds itself, and `make ci` passes with it |
| F | S5 | `#692` to `#701`, then `#419` | after phase E | The candidate is `aic`. The Rust compiler is removed or kept by a decision |

Each issue also names the issues that it depends on.

## Numbers Of The Gates

A ratio is the number of the candidate divided by the number of the reference, on the same machine, for the same inputs, both as release builds. A gate passes when both ratios are at most the limit, on `linux-x64` and on `macos-arm64`.

| Gate | Time | Peak memory | What is measured | Command |
|---|---|---|---|---|
| S1 (`#671`) | 3.0 | 3.0 | `tokens` and `ast --json` for the corpus | `make port-equal-all` |
| S2 (`#680`) | 2.0 | 2.0 | `check` and `ir` for the corpus, `std` and the candidate | `make port-equal-all` |
| S3 (`#685`) | 2.0 | 2.0 | `build` for the corpus | `make port-equal-all` |
| S4 (`#691`) | 2.0 | 2.0 | the commands of S4 for the corpus | `make port-equal-all` |
| S5 (`#694`) | 1.5 | 1.5 | `check`, debug builds and release builds of five programs, each also after a change of one file | `make port-speed` |

These commands do not exist yet. `#662` adds `make port-equal` and `make port-equal-all`: the report has both ratios, and a limit for each is an option of the tool. `#694` adds `make port-speed`. No gate can pass before its command exists.

The equal bytes of [port-decision.md](port-decision.md#milestones) are a condition of each gate too. A change of a number needs a decision of the owner and a line in this record.

## Rules For Each Issue Of The Port

1. The Definition of Done of [AGENTS.md](../../AGENTS.md) is valid for each issue. An issue is closed only when its pairs are on the ratchet list and `make ci` is green.
2. The candidate has the design of the reference: the same parts, the same order of steps, the same names where AICore allows it. A cleaner design waits until the reference is gone.
3. No part of the candidate knows a name of its own source, of a test or of a package. `make port-names-check` proves it, from `#667` on.
4. A change of a Rust file with the state `equal` changes the candidate in the same commit. The ratchet list in `make ci` enforces that.
5. A gap of the language or of `std` becomes an issue of its own, with the general feature in the title and not the compiler. The rule "Language Features Only" of [AGENTS.md](../../AGENTS.md) is valid.
6. Windows is out of scope. The systems are `linux-x64` and `macos-arm64`.

## A Change That Touches Both Compilers

This rule is for each issue of the language, not only for the port:

- Change the Rust compiler, `std` and the runtime. When the ledger says `equal` for a Rust file that you change, change its partner in `compiler/aicc/` in the same commit.
- A Rust file with the state `in-work` belongs to an open issue of the port. Name your change in that issue, so that the port gets it too.
- For each other state, nothing changes in the candidate.
- The ledger comes with `#664`. Until then, no file is `equal`, and an issue changes the Rust compiler only.
- The [rules for the frozen compiler](port-decision.md#rules-for-each-roadmap-issue) stay valid until `#672`.

## Evidence In An Issue

An issue of the port is closed with this comment:

```text
Implemented in <sha> on origin/main.
- Acceptance criteria: <one line each, with the test or the command that proves it>
- Equal: <command>: <pairs before> -> <pairs after> of <pairs of the corpus>; exceptions: <number>
- Ratios: time <number>, peak memory <number>, limit <number>, on <system>
- Ledger: <Rust files with a new state, and the state>
- Tests: make ci (pass); <targeted commands>
- Docs: <files>
```

An issue without pairs, for example one of phase A, writes "none" at "Equal", "Ratios" and "Ledger".

An issue of the language writes one line in its evidence:

```text
- Self-host: frozen compiler not touched; candidate: <partners changed, or "no Rust file with the state equal">
```
