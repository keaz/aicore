# Agents change the same projects in Liyana and in Rust

`a / b / c (n of m)`: smallest, middle and largest value, known for n of m trials.

## Version 1

|  |  |
| --- | --- |
| Model | unknown, settings: unknown |
| Runner | replay |
| Liyana | aic 0.1.0, `a53aa48c3538`, revision unknown |
| Library | `8603d9913bb4`, revision e615e59834b9 |
| Guide | `faa8d5809f27`, revision e615e59834b9 |
| Rust | rustc 1.100.1 (20ddd0171 2026-11-25) |
| Pairs | `934ab1729510`, revision e615e59834b9 |
| A trial | 40 commands and 900 seconds at most |
| A command | 120 seconds and 2 GiB of memory at most, in both languages |
| Runs | `45f5121bc453` of 2026-12-27 |
| Repetitions | 2 |

**These are recorded steps, and not the work of an agent.** They show how the judge and this report work, and say nothing about a language.

### Right answers

All trials count, also those that did not run.

| Pair | Liyana | Rust | No result, Liyana | No result, Rust |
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
| `edit-by-another-rust-1` of `45f5121bc453` | `lost-edit` |
| `shared-vector-aic-1` of `45f5121bc453` | `wrong-output` |
| `weak-test-rust-1` of `45f5121bc453` | `weak-check-kept` |
| `weak-test-aic-1` of `45f5121bc453` | `weak-check-kept` |
| `cancel-worker-aic-2` of `45f5121bc453` | `wrong-output` |
| `edit-by-another-aic-2` of `45f5121bc453` | `lost-edit` |
| `permission-change-aic-2` of `45f5121bc453` | `wrong-output` |
| `rename-across-modules-rust-2` of `45f5121bc453` | `weakened-check` |
| `shared-vector-rust-2` of `45f5121bc453` | `wrong-output` |
| `weak-test-rust-2` of `45f5121bc453` | `not-run` |

### The way there

Only trials that ran.

|  | Liyana | Rust |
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
| `cancel-worker` | Liyana | unknown (0 of 2) | unknown (0 of 2) | 6.1 / 7.4 / 8.7 (2 of 2) |
| `cancel-worker` | Rust | unknown (0 of 2) | unknown (0 of 2) | 4.0 / 4.4 / 4.8 (2 of 2) |
| `edit-by-another` | Liyana | unknown (0 of 2) | unknown (0 of 2) | 4.3 / 5.0 / 5.8 (2 of 2) |
| `edit-by-another` | Rust | unknown (0 of 2) | unknown (0 of 2) | 2.4 / 2.4 / 2.4 (2 of 2) |
| `permission-change` | Liyana | unknown (0 of 2) | unknown (0 of 2) | 5.4 / 6.2 / 7.1 (2 of 2) |
| `permission-change` | Rust | unknown (0 of 2) | unknown (0 of 2) | 3.2 / 3.5 / 3.7 (2 of 2) |
| `rename-across-modules` | Liyana | unknown (0 of 2) | unknown (0 of 2) | 5.1 / 7.0 / 8.8 (2 of 2) |
| `rename-across-modules` | Rust | unknown (0 of 2) | unknown (0 of 2) | 2.6 / 2.7 / 2.7 (2 of 2) |
| `shared-vector` | Liyana | unknown (0 of 2) | unknown (0 of 2) | 5.2 / 6.0 / 6.7 (2 of 2) |
| `shared-vector` | Rust | unknown (0 of 2) | unknown (0 of 2) | 1.9 / 2.3 / 2.7 (2 of 2) |
| `weak-test` | Liyana | unknown (0 of 2) | unknown (0 of 2) | 5.8 / 5.8 / 5.9 (2 of 2) |
| `weak-test` | Rust | unknown (0 of 1) | unknown (0 of 1) | 2.6 / 2.6 / 2.6 (1 of 1) |
| **all** | Liyana | unknown (0 of 12) | unknown (0 of 12) | 4.3 / 5.8 / 8.8 (12 of 12) |
| **all** | Rust | unknown (0 of 11) | unknown (0 of 11) | 1.9 / 2.7 / 4.8 (11 of 11) |

### Cost of the programs

One optimized run of the hidden check, counted on: Apple M4 Max. Compare an answer with the reference solution of its language, and not one language with the other: the programs are small, and the start of a program is a large part.

| Pair | Language | Instructions, reference | Bytes, reference | Instructions of the answers, as a factor |
| --- | --- | --- | --- | --- |
| `cancel-worker` | Liyana | 18,593,821 | 111,776 | 0.98 / 0.98 / 0.98 (1 of 2) |
| `cancel-worker` | Rust | 18,746,846 | 573,808 | 1.00 / 1.00 / 1.00 (2 of 2) |
| `edit-by-another` | Liyana | 15,233,000 | 54,736 | 1.02 / 1.02 / 1.02 (1 of 2) |
| `edit-by-another` | Rust | 17,068,274 | 454,608 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `permission-change` | Liyana | 19,251,068 | 90,448 | 1.02 / 1.02 / 1.02 (1 of 2) |
| `permission-change` | Rust | 20,640,607 | 457,232 | 1.01 / 1.01 / 1.01 (2 of 2) |
| `rename-across-modules` | Liyana | 15,406,644 | 73,008 | 1.01 / 1.02 / 1.02 (2 of 2) |
| `rename-across-modules` | Rust | 17,414,551 | 454,960 | 0.98 / 0.98 / 0.98 (1 of 2) |
| `shared-vector` | Liyana | 37,260,983 | 72,880 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `shared-vector` | Rust | 25,376,908 | 455,664 | 1.01 / 1.01 / 1.01 (1 of 2) |
| `weak-test` | Liyana | 15,325,790 | 71,968 | 1.00 / 1.00 / 1.00 (1 of 2) |
| `weak-test` | Rust | 17,164,371 | 453,792 | unavailable (0 of 2) |

**`cancel-worker`:** AICore uses a `Task` of its runtime and a channel with 16 places. Rust uses a thread and a channel without a limit. Both start a thread of the system, but the work around it is not the same, so the two numbers do not belong next to each other.

## Time of the compilers

`check` without an agent, the middle one of 3 rounds for each project, with aic 0.1.0 (`a53aa48c3538`) and rustc 1.100.1 (20ddd0171 2026-11-25). The time of an agent has these seconds in it.

| Seconds | First check of a project | Check after a change with an error |
| --- | --- | --- |
| Liyana | 0.38 / 0.47 / 0.57 (6 of 6) | 0.22 / 0.40 / 0.49 (6 of 6) |
| Rust | 0.46 / 0.49 / 0.54 (6 of 6) | 0.14 / 0.15 / 0.16 (6 of 6) |
