# Agents change the same projects in AICore and in Rust

`a / b / c (n of m)`: smallest, middle and largest value, known for n of m trials.

## Version 1

|  |  |
| --- | --- |
| Model | unknown, settings: unknown |
| Runner | replay |
| AICore | aic 0.1.0, `c95879358fa2`, revision unknown |
| Library | `8603d9913bb4`, revision 2bd6dbece9a2 |
| Guide | `faa8d5809f27`, revision 2bd6dbece9a2 |
| Rust | rustc 1.100.1 (20ddd0171 2026-11-25) |
| Pairs | `60d0b1e9ed9b`, revision 2bd6dbece9a2 |
| Limits | 40 commands and 900 seconds for a trial |
| Runs | `ac869e2f0f42` of 2026-12-26 |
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
| `edit-by-another-rust-1` of `ac869e2f0f42` | `lost-edit` |
| `shared-vector-aic-1` of `ac869e2f0f42` | `wrong-output` |
| `weak-test-rust-1` of `ac869e2f0f42` | `weak-check-kept` |
| `weak-test-aic-1` of `ac869e2f0f42` | `weak-check-kept` |
| `cancel-worker-aic-2` of `ac869e2f0f42` | `wrong-output` |
| `edit-by-another-aic-2` of `ac869e2f0f42` | `lost-edit` |
| `permission-change-aic-2` of `ac869e2f0f42` | `wrong-output` |
| `rename-across-modules-rust-2` of `ac869e2f0f42` | `weakened-check` |
| `shared-vector-rust-2` of `ac869e2f0f42` | `wrong-output` |
| `weak-test-rust-2` of `ac869e2f0f42` | `not-run` |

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
| `cancel-worker` | AICore | unknown (0 of 2) | unknown (0 of 2) | 1.6 / 2.2 / 2.7 (2 of 2) |
| `cancel-worker` | Rust | unknown (0 of 2) | unknown (0 of 2) | 1.3 / 1.5 / 1.6 (2 of 2) |
| `edit-by-another` | AICore | unknown (0 of 2) | unknown (0 of 2) | 1.6 / 1.6 / 1.6 (2 of 2) |
| `edit-by-another` | Rust | unknown (0 of 2) | unknown (0 of 2) | 0.9 / 0.9 / 0.9 (2 of 2) |
| `permission-change` | AICore | unknown (0 of 2) | unknown (0 of 2) | 1.6 / 1.9 / 2.3 (2 of 2) |
| `permission-change` | Rust | unknown (0 of 2) | unknown (0 of 2) | 1.1 / 1.2 / 1.3 (2 of 2) |
| `rename-across-modules` | AICore | unknown (0 of 2) | unknown (0 of 2) | 1.6 / 2.0 / 2.4 (2 of 2) |
| `rename-across-modules` | Rust | unknown (0 of 2) | unknown (0 of 2) | 1.0 / 1.0 / 1.0 (2 of 2) |
| `shared-vector` | AICore | unknown (0 of 2) | unknown (0 of 2) | 1.6 / 1.6 / 1.6 (2 of 2) |
| `shared-vector` | Rust | unknown (0 of 2) | unknown (0 of 2) | 0.6 / 0.8 / 1.0 (2 of 2) |
| `weak-test` | AICore | unknown (0 of 2) | unknown (0 of 2) | 1.6 / 1.6 / 1.6 (2 of 2) |
| `weak-test` | Rust | unknown (0 of 1) | unknown (0 of 1) | 0.9 / 0.9 / 0.9 (1 of 1) |
| **all** | AICore | unknown (0 of 12) | unknown (0 of 12) | 1.6 / 1.6 / 2.7 (12 of 12) |
| **all** | Rust | unknown (0 of 11) | unknown (0 of 11) | 0.6 / 1.0 / 1.6 (11 of 11) |

### Cost of the programs

One optimized run of the hidden check, counted on: Apple M4 Max. Compare an answer with the reference solution of its language, and not one language with the other: the programs are small, and the start of a program is a large part.

| Pair | Language | Instructions, reference | Bytes, reference | Instructions of the answers, as a factor |
| --- | --- | --- | --- | --- |
| `cancel-worker` | AICore | 18,241,690 | 111,776 | 1.01 / 1.01 / 1.01 (1 of 2) |
| `cancel-worker` | Rust | 18,709,844 | 573,808 | 1.00 / 1.00 / 1.00 (2 of 2) |
| `edit-by-another` | AICore | 15,177,830 | 54,736 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `edit-by-another` | Rust | 17,042,400 | 454,608 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `permission-change` | AICore | 19,094,174 | 90,448 | 1.01 / 1.01 / 1.01 (1 of 2) |
| `permission-change` | Rust | 20,625,060 | 457,232 | 1.02 / 1.02 / 1.02 (2 of 2) |
| `rename-across-modules` | AICore | 15,323,489 | 73,008 | 1.00 / 1.00 / 1.00 (2 of 2) |
| `rename-across-modules` | Rust | 17,081,675 | 454,960 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `shared-vector` | AICore | 37,179,958 | 72,880 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `shared-vector` | Rust | 25,361,715 | 455,664 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `weak-test` | AICore | 15,215,947 | 71,968 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `weak-test` | Rust | 17,059,774 | 453,792 | unavailable (0 of 2) |

## Time of the compilers

`check` without an agent, the middle one of 3 rounds for each project, with aic 0.1.0 (`c95879358fa2`) and rustc 1.100.1 (20ddd0171 2026-11-25). The time of an agent has these seconds in it.

| Seconds | First check of a project | Check after a change with an error |
| --- | --- | --- |
| AICore | 0.10 / 0.12 / 0.12 (6 of 6) | 0.10 / 0.11 / 0.12 (6 of 6) |
| Rust | 0.26 / 0.26 / 0.27 (6 of 6) | 0.08 / 0.08 / 0.08 (6 of 6) |
