# The Way To A Self-Hosted Compiler

*For the maintainer of AICore.*

Status: Accepted (2026-12-26)

Issue: `#563` (SELF-T0). Roadmap: `#420`. Related: `#419` (Rust reference compiler retirement), `#447` (the decision before this one).

[The Plan Of The Port](port-plan.md) (2026-12-29) completes this record: when each phase starts, the place of the new compiler, and the numbers of the gates. Its phases A and B start before version 1.0.

**Done on 2026-12-30:** the frozen compiler in `compiler/aic/`, its gates and its modes of `liyana build --compiler-mode` are removed (`#672`), because the port goes on after S1 ([the decision](s1-result.md#the-decision)). What this record says about them, and the rules for each roadmap issue, are history.

This record replaces the decision of 2026-10-11, which froze the self-host compiler and said nothing about the way to a complete one. Its rules for the frozen compiler are still valid. They are in this file now.

## Decision

1. The Rust compiler in `src/` is the only compiler for programs. It is the reference and the default.
2. The self-host compiler in `compiler/aic/` is frozen as a bootstrap demonstrator. It is not extended, and it is not a choice for user programs.
3. After version 1.0, the Rust compiler is ported to AICore part by part. The port does not start from the frozen compiler.
4. The frozen compiler is deleted when the first part of the port (S1) passes its gate.
5. The C runtime stays in C. "Self-hosted" means the compiler, not the runtime. The formatter, the language server and the other tools come last, or stay in Rust.

## Why The Frozen Compiler Is Not The Start

What it can and cannot do is in [README.md](https://github.com/keaz/aicore/blob/e9cb9db4/docs/selfhost/README.md#what-it-can-and-cannot-do), with a command for each statement. On 2026-12-26 it accepted 16 of the 135 files in `examples/core/` that pass `liyana check`, and it built one of these 16 (`python3 scripts/selfhost/check_statements.py --core-examples`). Three facts matter more than the numbers:

- It cannot build a program that prints.
- Its backend compares the names of called functions with a list of names, and most of them are functions of its own source. So "it builds itself" does not show that it can build other programs.
- It gives wrong results without a message, for example when an addition does not fit into an `Int`.

| Way | For | Against | Verdict |
|---|---|---|---|
| Extend the frozen compiler | It exists | Almost nothing is usable: names of its own source in the backend, slow lists, an old subset of the language | No |
| Start again with an own design | A clean design in good AICore | No reference for each step, and two compilers with different decisions for years | No |
| Port the Rust compiler part by part | Each part has an exact reference, and the test programs exist | Needs a stable language, and each change goes into both compilers during the port | **Yes** |

## Milestones

| Milestone | Content | Gate |
|---|---|---|
| S0 | This record, and true documents (`#563`) | Each statement of the documents has a command that proves it |
| S1 | Lexer, parser, syntax tree | `liyana tokens`, `liyana syntax` and all parse errors are equal, at most 3 times slower than Rust |
| S2 | Names, types, ownership, contracts, intermediate form | `liyana ast --json`, `liyana ir --emit json` and all diagnostics are equal |
| S3 | Code generation | The LLVM text is equal |
| S4 | Packages, driver, `check`, `build`, `test`, `run` | Stage 2 and stage 3 are equal bytes, and all tests of `make ci` pass with the new compiler |
| S5 | The new compiler is the default | One release with both compilers and no reported difference. Then `#419` is decided |

"Equal" means the same bytes as the Rust part, for all AICore files of this repository and for all wrong programs of the tests.

The issues are in the epic `#659`. What starts when, and the numbers for time and memory of each gate, are in [the plan](port-plan.md#phases).

## What Must Be Ready First

- Version 1.0, with a policy for language versions (`#573`). Without it, the language changes during the port.
- Faster `Vec`, `Bytes` and `String` (`#565`), because a compiler does little else.
- Enums that are as large as their largest variant (`#568`), because a syntax tree is made of enums.
- Only the functions that a program reaches are compiled (`#562`), and the results of the last build are used again (`#574`). Without both, each change of a large program costs minutes.
- Stack traces with files and lines, and variables in the debugger (`#567`).
- A program starts another one with a list of arguments and without a shell (`#558`), because the driver starts `clang`.

## When The Port Stops

S1 is the test of the whole plan. After S1, the port stops when one of these is true:

- The new lexer and parser are more than 3 times slower than the Rust parts, and no planned change of the compiler or of `std` corrects that.
- Equal bytes need so many exceptions that the comparison proves nothing.
- The work for both compilers delays corrections for users.

Then a new record says so. The work of S1 is not lost: it is the largest real program in AICore, and its tests stay as tests of the Rust compiler. The Rust compiler stays the only compiler, and `#419` is closed as "not planned".

## The Frozen Feature Subset

The subset is the language that the self-host gates covered on 2026-10-11:

- the cases in `tests/selfhost/parity_manifest.json`, `tests/selfhost/rust_vs_selfhost_manifest.json` and `tests/selfhost/stage_matrix_manifest.json`;
- the sources of the self-host compiler, so that `make selfhost-bootstrap` can still build stage0, stage1 and stage2.

Later features of the language are outside of the subset. The frozen compiler may refuse them with the diagnostics that it has.

## Rules For Each Roadmap Issue

These rules are valid until S1 passes its gate.

1. Implement the issue in the Rust compiler, std and runtime. Do not add the feature to `compiler/aic/`. When [the plan](port-plan.md#a-change-that-touches-both-compilers) asks for it, change the new compiler in `compiler/aicc/` too.
2. Keep the frozen self-host sources valid for the Rust compiler. `make selfhost-frozen-check` runs `liyana check` on every package under `compiler/aic/libs/` and `compiler/aic/tools/`, and `make ci` runs it. When a new checker rule rejects self-host source, fix that source in the same issue with the smallest change that keeps its behaviour. Then run `make selfhost-bootstrap` before the merge: the frozen compiler must still build itself, and it takes fewer forms of code than `liyana check`. `make ci` does not run the bootstrap, because it needs more than half an hour.
3. Keep `make test-selfhost` and `make selfhost-retirement-audit` green. Classify every new tracked Rust file in `docs/selfhost/rust-reference-retirement.v1.json`.
4. The self-host manifests point at sources such as `examples/core/*.aic`. Do not put roadmap-only syntax into those files; add a new example instead. When a change intentionally alters the result for a manifest case (for example a new checker rule rejects it), update the case's `expected` field in the same issue and say why in the commit message. Do not delete a manifest case to make a gate pass.
5. State the line "Self-host" of [the plan](port-plan.md#evidence-in-an-issue) in the issue evidence.
6. Corrections of the frozen compiler are accepted only when they keep the bootstrap or an existing manifest case working. When a correction changes a statement in [README.md](https://github.com/keaz/aicore/blob/e9cb9db4/docs/selfhost/README.md#what-it-can-and-cannot-do), change the statement too.

## The Names `supported` And `default`

Some gates, reports and files have the word "supported" in their name: the mode `supported`, the status `supported-ready` and the file `supported-operation-runbook.md`. The word means only that the evidence of the bootstrap is complete. It is not a promise to users. The names stay, because reports, checksums and gates use them, and all of them go away with the frozen compiler.

The mode `default` has one use: `liyana build compiler/aic/tools/aic_selfhost -o <artifact>` in this repository. `liyana build` refuses the modes `selfhost`, `supported` and `default` for every program outside of `compiler/aic/`.

## Consequences

- `#419` stays deferred until S5, and `make selfhost-retirement-audit` keeps reporting `status=deferred`.
- The frozen compiler falls further behind the language. No document, help text or message calls it a compiler for users.
- The bootstrap gates stay in CI until S1. They test that the Rust compiler still builds a program of 44,000 lines correctly.

## Changing The Decision

A change of the way, of a gate or of the stop conditions needs a new record in this directory that replaces this one.
