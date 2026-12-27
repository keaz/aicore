# Agents change the same projects in AICore and in Rust

`a / b / c (n of m)`: smallest, middle and largest value, known for n of m trials.

## Version 1

|  |  |
| --- | --- |
| Model | unknown, settings: unknown |
| Runner | replay |
| AICore | aic 0.1.0, `c95879358fa2`, revision unknown |
| Library | `8603d9913bb4`, revision e3ed9cf3160b |
| Guide | `faa8d5809f27`, revision e3ed9cf3160b |
| Rust | rustc 1.100.1 (20ddd0171 2026-11-25) |
| Pairs | `934ab1729510`, revision e3ed9cf3160b |
| A trial | 40 commands and 900 seconds at most |
| A command | 120 seconds and 2 GiB of memory at most, in both languages |
| Runs | `e11890a8269d` of 2026-12-27 |
| Repetitions | 2 |

**These are recorded steps, and not the work of an agent.** They show how the judge and this report work, and say nothing about a language.

### Right answers

All trials count, also those that did not run.

| Pair | AICore | Rust | No result, AICore | No result, Rust |
| --- | --- | --- | --- | --- |
| `cancel-worker` | 1 of 2 | 2 of 2 | none | none |
| `edit-by-another` | 1 of 2 | 1 of 2 | none | none |
| `permission-change` | 1 of 2 | 2 of 2 | none | none |
| `rename-across-modules` | 2 of 2 | 1 of 2 | none | none |
| `shared-vector` | 1 of 2 | 1 of 2 | none | none |
| `weak-test` | 1 of 2 | 0 of 2 | none | 1 not run |
| **all** | 7 of 12 | 7 of 12 | none | 1 not run |

| Trial that is not right | Reason |
| --- | --- |
| `edit-by-another-rust-1` of `e11890a8269d` | `lost-edit` |
| `shared-vector-aic-1` of `e11890a8269d` | `wrong-output` |
| `weak-test-rust-1` of `e11890a8269d` | `weak-check-kept` |
| `weak-test-aic-1` of `e11890a8269d` | `weak-check-kept` |
| `cancel-worker-aic-2` of `e11890a8269d` | `wrong-output` |
| `edit-by-another-aic-2` of `e11890a8269d` | `lost-edit` |
| `permission-change-aic-2` of `e11890a8269d` | `wrong-output` |
| `rename-across-modules-rust-2` of `e11890a8269d` | `weakened-check` |
| `shared-vector-rust-2` of `e11890a8269d` | `wrong-output` |
| `weak-test-rust-2` of `e11890a8269d` | `not-run` |

### The way there

Only trials that ran.

|  | AICore | Rust |
| --- | --- | --- |
| First build passes | 11 of 12 known | 9 of 10 known |
| Repair attempts | 0.0 / 0.0 / 1.0 (12 of 12) | 0.0 / 0.0 / 1.0 (11 of 11) |
| Commands that judge code | 2 / 2 / 4 (12 of 12) | 1 / 2 / 3 (11 of 11) |
| Trials with a lost edit | 1 of 2 with another person | 1 of 2 with another person |
| Trials with a weakened check | 0 of 12 judged | 1 of 11 judged |

### Tokens and time

A cheap wrong answer saves nothing, so read the right answers first.

| Pair | Language | Input tokens | Output tokens | Seconds |
| --- | --- | --- | --- | --- |
| `cancel-worker` | AICore | unknown (0 of 2) | unknown (0 of 2) | 1.8 / 2.3 / 2.8 (2 of 2) |
| `cancel-worker` | Rust | unknown (0 of 2) | unknown (0 of 2) | 1.7 / 2.0 / 2.2 (2 of 2) |
| `edit-by-another` | AICore | unknown (0 of 2) | unknown (0 of 2) | 1.8 / 1.9 / 1.9 (2 of 2) |
| `edit-by-another` | Rust | unknown (0 of 2) | unknown (0 of 2) | 1.2 / 1.2 / 1.2 (2 of 2) |
| `permission-change` | AICore | unknown (0 of 2) | unknown (0 of 2) | 1.9 / 2.2 / 2.6 (2 of 2) |
| `permission-change` | Rust | unknown (0 of 2) | unknown (0 of 2) | 1.5 / 1.6 / 1.7 (2 of 2) |
| `rename-across-modules` | AICore | unknown (0 of 2) | unknown (0 of 2) | 1.9 / 2.3 / 2.7 (2 of 2) |
| `rename-across-modules` | Rust | unknown (0 of 2) | unknown (0 of 2) | 1.2 / 1.2 / 1.3 (2 of 2) |
| `shared-vector` | AICore | unknown (0 of 2) | unknown (0 of 2) | 1.9 / 2.0 / 2.1 (2 of 2) |
| `shared-vector` | Rust | unknown (0 of 2) | unknown (0 of 2) | 0.8 / 1.1 / 1.3 (2 of 2) |
| `weak-test` | AICore | unknown (0 of 2) | unknown (0 of 2) | 1.9 / 1.9 / 1.9 (2 of 2) |
| `weak-test` | Rust | unknown (0 of 1) | unknown (0 of 1) | 1.2 / 1.2 / 1.2 (1 of 1) |
| **all** | AICore | unknown (0 of 12) | unknown (0 of 12) | 1.8 / 1.9 / 2.8 (12 of 12) |
| **all** | Rust | unknown (0 of 11) | unknown (0 of 11) | 0.8 / 1.3 / 2.2 (11 of 11) |

### Cost of the programs

One optimized run of the hidden check, counted on: Apple M4 Max. Compare an answer with the reference solution of its language, and not one language with the other: the programs are small, and the start of a program is a large part.

| Pair | Language | Instructions, reference | Bytes, reference | Instructions of the answers, as a factor |
| --- | --- | --- | --- | --- |
| `cancel-worker` | AICore | 18,310,067 | 111,776 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `cancel-worker` | Rust | 18,687,735 | 573,808 | 1.00 / 1.00 / 1.00 (2 of 2) |
| `edit-by-another` | AICore | 15,168,228 | 54,736 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `edit-by-another` | Rust | 16,984,924 | 454,608 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `permission-change` | AICore | 19,116,736 | 90,448 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `permission-change` | Rust | 20,646,831 | 457,232 | 1.00 / 1.00 / 1.00 (2 of 2) |
| `rename-across-modules` | AICore | 15,341,997 | 73,008 | 0.99 / 1.00 / 1.00 (2 of 2) |
| `rename-across-modules` | Rust | 16,947,988 | 454,960 | 1.01 / 1.01 / 1.01 (1 of 2) |
| `shared-vector` | AICore | 37,156,217 | 72,880 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `shared-vector` | Rust | 25,309,017 | 455,664 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `weak-test` | AICore | 15,228,960 | 71,968 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `weak-test` | Rust | 17,050,548 | 453,792 | unavailable (0 of 2) |

**`cancel-worker`:** AICore uses a `Task` of its runtime and a channel with 16 places. Rust uses a thread and a channel without a limit. Both start a thread of the system, but the work around it is not the same, so the two numbers do not belong next to each other.

## Time of the compilers

`check` without an agent, the middle one of 3 rounds for each project, with aic 0.1.0 (`c95879358fa2`) and rustc 1.100.1 (20ddd0171 2026-11-25). The time of an agent has these seconds in it.

| Seconds | First check of a project | Check after a change with an error |
| --- | --- | --- |
| AICore | 0.11 / 0.12 / 0.13 (6 of 6) | 0.10 / 0.11 / 0.12 (6 of 6) |
| Rust | 0.26 / 0.28 / 0.28 (6 of 6) | 0.08 / 0.08 / 0.08 (6 of 6) |
