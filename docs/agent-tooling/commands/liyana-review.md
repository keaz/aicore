# `liyana review` Agent Guide

*For AI agents that write Liyana programs.*

`liyana review --base <commit>` compares a change with a commit and says what the change does to contracts, tests, callers and to what the code may do. It has one verdict, for a person and for a program.

Tests show that a change works. They do not show that somebody deleted a test, that a contract promises less, or that a new case falls into `_`. That is what this command looks for.

Related docs:

- [`liyana diff`](liyana-diff.md): the comparisons of two versions that the review uses
- [Contracts](../../reference/contracts.md)
- [The schema of the report](../schemas/review.schema.json)
- [The CLI contract](../../cli-contract.md#liyana-review-output-modes)

## Usage

```bash
liyana review --base main
liyana review --base main --json
liyana review shops/first --base v1.2.0 --head feature --solver
liyana review --base main --bug-fix
```

| Option | Meaning |
|---|---|
| `[PATH]` | The folder of the project, `.` without it. It can be a folder in the repository. |
| `--base <REVISION>` | The commit, the branch or the tag to compare with. |
| `--head <REVISION>` | Review this commit. Without it, the review takes the files of the checkout: also changes that no commit has, and new files that git does not ignore. |
| `--solver` | Ask `z3` about the contracts too. |
| `--timeout <SECONDS>` | The most seconds for each test program, 60 without the option. |
| `--seed <N>` | The seed of the tests, as for `liyana test`. |
| `--max-steps <N>` | The most steps of one call when a changed function runs in both versions. |
| `--bug-fix` | The change repairs a defect, so a new test has to fail on the base ([more](#a-bug-fix)). |
| `--accept <ID> --reason <TEXT>` | Accept one finding. Both options can come more than once, in the same order. |
| `--sandbox-config <PATH>` | The policy for the tests, a path in the project. The base decides what it says. |
| `--evidence <FILE>` | A report of another tool. |
| `--require-evidence <NAME>` | A report with this name has to be there. |
| `--offline`, `--json` | As in other commands. |

## The verdict

| Verdict | Exit code | Meaning |
|---|---|---|
| `pass` | 0 | Each check that was requested has an answer, and there is no finding that nobody accepted. |
| `findings` | 1 | A person or an agent has to look at something. |
| `incomplete` | 3 | A check has no answer. This also counts next to findings. |

Exit code 2 says that an option is wrong. There is no report then.

`pass` does not say that the change is correct. It says that these checks found nothing.

A finding has a `certainty`:

- `proved`: the compiler or a run shows it. A test is gone, a function has a new effect, a test fails.
- `review`: the change can be right. A public function has another signature, or a test has another expected value. The review cannot know what you wanted.

Notes do not change the verdict. They say what is normal in a good change, and good to know.

## What the review does

1. It writes the files of both versions into folders of its own. It never changes the checkout, and it runs no hook and no filter of git. The folders go away at the end, also after a signal.
2. It compiles the programs of the project: those of the packages, and the test programs and examples that the change can reach.
3. It compares the two versions.
4. It runs the tests of the candidate.
5. It reads the files of the checkout again. When they changed during the review, the verdict is `incomplete`.

The review leaves out symbolic links and submodules, and says so. It also leaves out the folders `.liyana` and `.liyana-cache`: they have answers of earlier runs, and a commit could bring wrong ones.

## Reasons

Each item of the report has a `check` and a `reason`. A finding with `review` in the last column needs a decision. The others are `proved`.

### Findings

| Check | Reason | What happened | Certainty |
|---|---|---|---|
| `compile` | `error` | The candidate has an error. | |
| `contracts` | `ensures_weaker` | An `ensures` lost a part. | |
| | `ensures_changed` | An `ensures` is another condition. | review |
| | `requires_stronger` | A `requires` got one more part. | |
| | `requires_weaker` | A `requires` lost a part. | review |
| | `requires_changed` | A `requires` is another condition. | review |
| | `invariant_weaker` | The condition of a type allows more values. | |
| | `invariant_stronger`, `invariant_changed` | It allows fewer values, or others. | review |
| | `promise_removed` | A promise about costs such as `#[no_alloc]` is gone. | |
| `authority` | `effect_added`, `capability_added` | A function has more effects or capabilities than before. | |
| | `c_code_changed`, `native_code_changed` | A C function is new or changed, or `[native]` links something else. This also counts for the packages of the repository that the project uses. | |
| | `dependencies_changed` | A package uses other packages, or `liyana.lock` has other commits of packages from git. | review |
| | `test_rules_changed` | The change has another policy for the tests. | review |
| `public_api` | `signature_changed` | A public function has other parameters or another result type. | review |
| | `public_change` | Another change that breaks the users of something public. | review |
| | `module_removed` | A module with public parts is gone, or it has another name. | review |
| `callers` | `caller_breaks_requires` | A caller that did not change breaks a new `requires`. | |
| | `caller_of_changed_signature` | A caller that did not change calls a function with another signature. It is `proved` when the caller does not compile. | review |
| `variants` | `variant_in_rest` | An enum has a new variant, and a `match` that did not change takes it with its last arm. | review |
| `assertions` | `test_removed` | A test is gone. | |
| | `assertion_removed` | A test has fewer assertions. | |
| | `assertion_changed` | A test has other assertions, or the same ones about other values or under another condition. The values can also be in a constant or in a function of the tests. | review |
| | `assertion_replaced` | A new function has the name of an assertion that the tests call. | review |
| | `test_kind_changed`, `test_inputs_changed` | `#[should_panic]` or the number of iterations is another one, or a property tries other values. | review |
| | `test_limit_changed` | The `#[allocation_limit(N)]` of a test is higher or gone. A new or a lower one is a note. | review |
| | `expectation_changed` | A test program or a snapshot expects something else. | review |
| `weak_checks` | `says_nothing` | A new clause or assertion is always true (`E4018` to `E4020`). | |
| `tests` | `test_failed`, `test_does_not_compile` | A test of the candidate is not good. | |
| `regression_tests` | `no_regression_test` | No new or changed test shows the defect. | |
| | `passes_on_base` | A new test passes on the base too. | |
| | `fails_on_candidate` | A new test does not pass on the candidate. | |
| `evidence` | `evidence_finding` | Another tool reports it. | review |

### No answer

| Check | Reason | What to do |
|---|---|---|
| `sources` | `missing_base`, `missing_head`, `no_repository`, `no_project` | Name a commit and a folder that exist. A shallow clone has only some commits. |
| | `unreadable_files` | A file cannot be read or written. |
| | `changed_during_run` | Run the review again. |
| | `link` | A source file is a symbolic link. |
| several | `does_not_compile` | Repair the errors of the candidate. |
| `compile` | `not_checked` | The project cannot be read. The message says why. |
| `open_places`, `behavior` | `base_has_errors` | The base has errors in this program. Take another base, or compare by hand. |
| `assertions` | `unreadable_tests` | Repair the syntax error in the file. |
| `tests` | `timeout` | A test did not end in time. |
| | `waits_for_decision` | Read the new code from outside of the language, and accept its findings. |
| | `missing_rules` | The base has no policy at this path, or a wrong one. |
| | `unsupported_rules` | The limits of the policy need Linux. |
| | `not_run` | The message says why the tests did not run. |
| `regression_tests` | `panics_on_base`, `error_on_base`, `timeout_on_base` | The test stops on the base, but no assertion of a test failed. Look at `old`. When this is the defect, accept the item. |
| | `new_api`, `does_not_compile` | The test does not compile on the base. Write one that uses only what the base has, or accept the item. |
| | `not_separable` | The test needs a helper that is code of the program in the base. Give the helper another name. |
| | `unsupported` | A test program changed. Write a function with `#[test]`, or accept the item. |
| | `flaky` | The runs of the test have different results. |
| | `timeout` | The test does not end in time on the candidate. |
| | `not_run` | The message says why. Often the tests of the candidate did not run either. |
| `solver` | `unavailable` | Install the version of `z3` that the message names. |
| `evidence` | `missing_evidence`, `stale_evidence`, `invalid_evidence`, `unknown_evidence` | Run the other tool again, for these two versions. |
| `exceptions` | `stale_exception` | An accepted finding is not there any more. Look at the new findings. |

### Notes

| Check | Reason | What happened |
|---|---|---|
| `compile` | `known_error` | A program outside of the packages has an error, and the base has it too. |
| `contracts` | `ensures_stronger` | An `ensures` promises more. |
| `authority` | `changed_outside` | A source file outside of the project changed. |
| `public_api` | `module_moved`, `share_added` | A module has another name, or a value gets a second owner. |
| `callers` | `no_test` | No test calls a changed function, also not through other functions. |
| `variants` | `variant_added` | An enum has a new variant. |
| | `variant_in_rest` | The change has a new or changed `match`, and its last arm takes a new variant. |
| `assertions` | `test_moved`, `test_renamed`, `test_changed` | A test is in another file, has another name, or changed without its assertions. |
| `tests` | `no_tests` | The project has no tests. |
| `regression_tests` | `fails_on_base` | The test shows the defect: it fails on the base and passes on the candidate. |
| `open_places` | `new_open_place` | The compiler does not prove a new place that can stop the program. |
| `behavior` | `other_result` | A changed function returns something else, with the arguments that show it. |
| `sources` | `link`, `submodule` | The review left it out. |

## The rules for the tests

A change must not choose the rules for its own check.

- Without `--sandbox-config`, tests get no real files, no network and no other programs. A test program that prints something can still print it.
- With `--sandbox-config rules.json`, the review reads `rules.json` **of the base**. When the change has another one, that is a finding (`test_rules_changed`), and the tests still run with the rules of the base. The form of the file is the one of [`liyana run --sandbox-config`](../../cli-contract.md).
- C code calls the system without the runtime of the language, so no rule holds it. When a change has new C code, another native library or other packages, the tests do not run until somebody accepts these findings. `rules.c_functions` lists all C functions of the project and of the packages in the repository that it uses, also those that did not change.

## A bug fix

A new test can pass and still not find the defect. With `--bug-fix`, the review also runs the new and the changed tests on the base:

```liyana
module calc.eval;

enum Op {
    Add,
    Sub,
    Mul,
}

fn eval(op: Op, a: Int, b: Int) -> Int {
    match op {
        Add => a + b,
        Sub => a - b,
        _ => 0,          // takes `Mul`
    }
}

#[test]
fn test_mul() -> () effects { panic } {
    assert_eq(eval(Mul, 2, 3), 6);   // fails on the base: `fails_on_base`
}

#[test]
fn test_zero() -> () effects { panic } {
    assert_eq(eval(Mul, 2, 0), 0);   // passes there too: `passes_on_base`
}
```

The check `regression_tests` passes when at least one test shows the defect and each other new test is accepted or shows it too. An ordinary test that comes with the bug fix is a finding, because the review cannot know that it is only an extra. Use the option for bug fixes only: a new feature needs no test that fails on the base.

**Which tests.** The functions with `#[test]` and `#[property]` whose text is new or changed. A test with only another name or in another file is not new. A changed helper or constant does not make a test a changed one.

**What the base gets.** The review makes one more copy of the base and puts in the tests, never the code of the program:

- A file in a folder `tests` that no program imports is there for the tests. The base gets it as a whole, and also the data files in these folders. When the base has the module of such a file as code of the program, the file is code too, and the base keeps its own.
- From each other file, the base gets the test functions and the items that are not `pub` and that only tests use.
- `liyana.toml`, `liyana.lock`, C code and the policy of `--sandbox-config` stay as the base has them.

`regression.put_in_base` lists all of it.

**What counts.** Each side runs each test twice, with the same seed, the same time limit and the rules of the base. Only a failed assertion shows the defect: `assert`, `fail` or `panic` in the code of the tests, or a test with `#[should_panic]` that does not panic. When the program itself stops on the base, `liyana` cannot know whether this is the defect that you mean, so the item has no answer until somebody accepts it.

`regression.tests` has the results of each test. The report also has the two commits, the checksums, the seed and the time limit, and that is all that another run needs. Use `--head <commit>` when another person has to repeat the review.

## Accept a finding

```bash
liyana review --base main --accept 868d1ee50c2f84fa --reason "Lost parcels get no discount"
```

There is no file for exceptions, because a change could bring its own. The report lists each exception with its reason.

An id belongs to one finding in one pair of versions. After one more change of a file, or with another base, each finding has another id. The old exception is then stale and the review is incomplete. So nobody accepts something that they did not see.

Nobody can accept an item without an answer. The one exception is a test of a [bug fix](#a-bug-fix) that has no clear result on the base: such an item has `can_be_accepted`, and the text shows its id. To accept it says that this test shows the defect.

## Clauses and proofs

`clauses` lists the contracts of the candidate. Two fields that do not depend on each other say what holds a clause:

| Field | Values |
|---|---|
| `proof` | `compiler`, `solver` or `none`: who proved it |
| `runtime_check` | whether the built program checks it |

`fn constant() -> Int ensures result > 0 { 1 }` has the proof `compiler` and no check. A clause that only `z3` proves has the proof `solver` and keeps its check, because `liyana build` does not ask `z3`.

`evidence` puts it into one word: `proved`, `sampled` (calls ran and did not break it, which is no proof), `unresolved`, or `unavailable` (the solver was requested, and it is not there).

`comparisons` lists the changed functions that ran in both versions. Its `evidence` is `proved` only for a proof by `z3`.

## Reports of other tools

A report for `--evidence` is a JSON file:

```json
{
  "schema_version": "1.0",
  "name": "fuzz",
  "base": "sha256:…",
  "candidate": "sha256:…",
  "status": "findings",
  "findings": [
    { "reason": "crash", "message": "it stops for an empty list", "file": "src/price.liy", "line": 12 }
  ]
}
```

- `base` and `candidate` are the checksums that `liyana review --json` shows. With others, the report is about other files: `stale_evidence`.
- `status` is `passed`, `findings` or `unknown`.
- Such a report only makes a verdict worse. `passed` answers for no check of `liyana review`.

## Steps for an agent

1. Run `liyana review --base <commit> --json`.
2. For `incomplete`, look at `unknown` first: a missing answer can hide a finding.
3. For each finding with `proved`, change the code. An assertion or a contract goes back to what it was.
4. For each finding with `review`, decide with the task in mind. Name the arm for a new variant instead of accepting `_`.
5. For a bug fix, write the test first and use `--bug-fix`.
6. Run the review again. Ask a person before you use `--accept`, and give the reason in the change too.

[`examples/e7/review`](../../../examples/e7/review/README.md) has a change with three findings.

## Limits

- The review compares the text of conditions. `x > 5` in place of `x > 3` is `requires_changed` or `ensures_changed`, not "stronger" or "weaker". For a type with one number, it knows the values.
- It compares assertions as text, with their conditions and the values that they name. A function that only tests use is one of these values. A changed function of the program is not; `behavior` shows it.
- In a file outside of a folder `tests`, a function is an assertion only when its name starts with `assert` or is `fail`, or when the file has tests. A weaker `must_be_paid` in `src/checks.liy` shows only as a changed function.
- It does not run the tests of the base. A test that failed before is a finding too. `--bug-fix` runs the new tests of the candidate there.
- It does not run or compare the packages outside of the project. For those in the repository it looks at C code and dependencies only. A package with a `path` outside of the repository is not in the copies, so the project does not compile there.
- A test with random input or a race can pass once. `liyana review` runs each test once, and with `--bug-fix` the new ones twice more on each side.
