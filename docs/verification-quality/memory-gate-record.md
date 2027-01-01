# Record of the counts gate and the ownership gate

Two steps of the job `memory-linux` in `ci.yml` only warn today: `Memory counts` ([counts gate](memory-gates.md#counts-gate)) and `Ownership` ([ownership gate](memory-gates.md#ownership-gate)). This page records what they said about each commit on `main`, so that the owner can decide when they may stop a build ([#645](https://github.com/keaz/aicore/issues/645)).

It says nothing about the seven full nightly runs. [#591](https://github.com/keaz/aicore/issues/591) counts those.

## State

State after the run for `bdbbed49`, on 27 December 2026. All times are UTC.

| | Memory counts | Ownership |
|---|---|---|
| First measured run | [`df918309`](https://github.com/keaz/aicore/actions/runs/51935480767/job/160575341378), 26 December, 10:35 | [`2efa4857`](https://github.com/keaz/aicore/actions/runs/51964659813/job/160682692624), 26 December, 14:58 |
| Measured runs | 22 | 20 |
| Coverage | 13 of 13 programs in each run | 13 of 13 programs in each run |
| Results | 22 passed | 18 passed, 2 failed |
| False findings | none known | none confirmed; [two findings](#findings) wait for a reviewer |
| Runs without a result after the first one | none | none |
| Period to wait for | `memory-gates.md` names none; the owner decides | 14 days in a row without a false finding |
| Last new start of the period | no period | none so far |
| Earliest end | open | 9 January 2027, 14:58, when neither finding is false |
| Must be done before | nothing | [#640](https://github.com/keaz/aicore/issues/640) and [#641](https://github.com/keaz/aicore/issues/641) |
| Can stop a build | no | no |

A change of the gate for #640 or #641 can change what it finds. The reviewer then decides whether the 14 days start again with that commit.

## Findings

A finding of the ownership gate is false when the function costs no more than before. The period starts again after a false finding. A finding that is right, but that the reviewer accepts, does not start it again.

| Commit | Finding | Cause | Decision |
|---|---|---|---|
| [`e964d50c`](https://github.com/keaz/aicore/actions/runs/52055675249/job/160958050575) | `std.vec::sort`: a second owner on every turn of a loop, and 9 more | `bcc01832` ([#571](https://github.com/keaz/aicore/issues/571)): the new sort merges between two vectors and takes elements from one of them | open |
| [`c24473dd`](https://github.com/keaz/aicore/actions/runs/52064108369/job/160994849022) | `std.io::flush_stream`: new copy, and 2 more | `9ca4af1a` ([#617](https://github.com/keaz/aicore/issues/617)): a file now has a buffer, and the function writes it out | open |

The code of both functions changed at the places that the gate names. The reviewer decides whether they cost more. For `sort` that includes the whole function, because the new sort was made to be faster. If a finding is false, the period starts again at its commit, and the gate or the compiler gets a correction and a test.

These findings only gave a warning, and the runs passed:

- Memory counts: [`7f11671c`](https://github.com/keaz/aicore/actions/runs/51961805987/job/160657724561) has more memory operations than the commit before in `json`, `tasks`, `read_fields` and `structs`, and [`e964d50c`](https://github.com/keaz/aicore/actions/runs/52055675249/job/160958050575) in `json`. The reviewed counts of these commits have the new numbers.
- Ownership: in [`4227bde2`](https://github.com/keaz/aicore/actions/runs/51971373793/job/160701740948) `std.time::pad_year` is worse than in the commit before, in a way that cannot stop a build.

## Runs

Each row is a push to `main`, with its last commit. The link opens the job `Linux Memory Gates`. This job was green in each row, also where another job of the run failed.

| Time | Commit | Memory counts | Ownership |
|---|---|---|---|
| 26 December, 09:55 | [`b328e96a`](https://github.com/keaz/aicore/actions/runs/51931090817/job/160561323070) | not measured | not measured |
| 26 December, 10:35 | [`df918309`](https://github.com/keaz/aicore/actions/runs/51935480767/job/160575341378) | passed, 13 same | not measured |
| 26 December, 12:48 | [`7e584e59`](https://github.com/keaz/aicore/actions/runs/51949992875/job/160620848386) | passed, 12 same, 1 better | not measured |
| 26 December, 14:33 | [`7f11671c`](https://github.com/keaz/aicore/actions/runs/51961805987/job/160657724561) | passed, 13 same, warning | not measured |
| 26 December, 14:58 | [`2efa4857`](https://github.com/keaz/aicore/actions/runs/51964659813/job/160682692624) | passed, 13 same | passed, 13 same |
| 26 December, 15:55 | [`4227bde2`](https://github.com/keaz/aicore/actions/runs/51971373793/job/160701740948) | passed, 13 same | passed, 13 same, warning |
| 26 December, 16:46 | [`70608326`](https://github.com/keaz/aicore/actions/runs/51977593082/job/160721007762) | passed, 13 same | passed, 13 same |
| 26 December, 17:40 | [`926e03df`](https://github.com/keaz/aicore/actions/runs/51984059585/job/160733904351) | passed, 13 same | passed, 13 same |
| 26 December, 18:11 | [`aa688b74`](https://github.com/keaz/aicore/actions/runs/51987840900/job/160749314232) | passed, 13 same | passed, 13 same |
| 26 December, 19:56 | [`f7cc663f`](https://github.com/keaz/aicore/actions/runs/52000488506/job/160795991204) | passed, 13 same | passed, 13 same |
| 26 December, 21:14 | [`2526017c`](https://github.com/keaz/aicore/actions/runs/52009566128/job/160809772196) | passed, 13 same | passed, 13 same |
| 26 December, 21:39 | [`5838a298`](https://github.com/keaz/aicore/actions/runs/52012577869/job/160841257443) | passed, 13 same | passed, 13 same |
| 27 December, 02:47 | [`89f02af2`](https://github.com/keaz/aicore/actions/runs/52046479306/job/160928131309) | passed, 13 same | passed, 13 same |
| 27 December, 04:17 | [`e964d50c`](https://github.com/keaz/aicore/actions/runs/52055675249/job/160958050575) | passed, 13 same, warning | **failed**, warning |
| 27 December, 05:40 | [`c24473dd`](https://github.com/keaz/aicore/actions/runs/52064108369/job/160994849022) | passed, 13 same | **failed**, warning |
| 27 December, 07:07 | [`4a22ea7a`](https://github.com/keaz/aicore/actions/runs/52072907349/job/161013079169) | passed, 13 same | passed, 13 same |
| 27 December, 09:57 | [`e4aa1a20`](https://github.com/keaz/aicore/actions/runs/52091349835/job/161072266464) | passed, 5 same, 8 better | passed, 13 same |
| 27 December, 11:00 | [`aa675c66`](https://github.com/keaz/aicore/actions/runs/52098450183/job/161094913201) | passed, 13 same | passed, 13 same |
| 27 December, 12:42 | [`9bc0acc4`](https://github.com/keaz/aicore/actions/runs/52110199681/job/161146764494) | passed, 13 same | passed, 13 same |
| 27 December, 14:23 | [`0ae4c6d5`](https://github.com/keaz/aicore/actions/runs/52122296379/job/161189254510) | passed, 13 same | passed, 13 same |
| 27 December, 15:28 | [`67215dd2`](https://github.com/keaz/aicore/actions/runs/52130285818/job/161197002215) | passed, 13 same | passed, 13 same |
| 27 December, 16:12 | [`dfbc6381`](https://github.com/keaz/aicore/actions/runs/52135743542/job/161214415462) | passed, 13 same | passed, 13 same |
| 27 December, 16:36 | [`bdbbed49`](https://github.com/keaz/aicore/actions/runs/52138657683/job/161269984147) | passed, 13 same | passed, 13 same |

"Same" and "better" count the 13 programs against their reviewed files. "Warning" means that the comparison with the commit before found a loss. "Not measured" means that the commit did not have the gate yet, or, at `df918309`, `7e584e59` and `7f11671c`, only the counts gate. At `2efa4857` the ownership gate compared `std` with the commit before, but not the programs, because that commit had no reviewed reports.

## How to go on

**Add a row** for each push to `main`:

```bash
gh run list --repo keaz/aicore --workflow ci.yml --branch main --event push
gh run view RUN_ID --repo keaz/aicore --log | grep -E "(memory-counts|ownership): [A-Z]+:"
```

- Only a run with a result counts. `UNMEASURED`, `SKIPPED`, a cancelled job and a day without a run are gaps. Write them down with their date. They are no evidence, and a day with a gap is not one of the 14.
- Write each finding that can stop a build into the table of findings, with the decision of the reviewer. After a false one, write the new start of the period into "State".

**To turn a gate on**, all of this must be true. The owner of the repository decides, and the decision goes to this page with its date and commit.

1. The period is over, no finding is open, and for the ownership gate #640 and #641 are done.
2. A change that makes a program worse fails with the variable, and passes after the change is taken back. This must also hold when the change updates its own reviewed file.
3. The change sets `LIYANA_REQUIRE_MEMORY_COUNTS=1` at the step `Memory counts`, or `LIYANA_REQUIRE_OWNERSHIP=1` at the step `Ownership`. Each gate has a change of its own.

**To accept a loss for some time**, use an [exception](memory-gates.md#exceptions) with an owner, a reason and a last day.

**To turn a gate off again**, remove its variable. Nothing else depends on it. Write the reason and the date here, and start the period again when the gate was wrong.
