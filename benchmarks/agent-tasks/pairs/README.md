# Pairs of projects in Liyana and Rust

How well does an AI agent change a project with several files in Liyana, and how well in Rust? Each folder here is one pair: the same small project in both languages, and one task. `scripts/ci/agent-pairs.py` gives both sides to an agent, judges the answers with tests that the agent does not see, and makes a page with the results.

This says something about agents. How fast compiled programs are is another question: see [program speed](../../../docs/verification-quality/program-speed.md).

**No comparison with a model has run yet.** The [example report](../example/report.md) has recorded steps in the place of an agent. It shows how the judge and the report work, and nothing about a language.

## The pairs

| Pair | Change | What a wrong answer does |
|---|---|---|
| `rename-across-modules` | Rename a function and a field in all modules and tests | Renames the function with the same name in another module, changes the printed text, or keeps the old name |
| `permission-change` | A calculation stops reading files, and another module starts to write one | Still reads the file, or says that a file was saved when it was not |
| `cancel-worker` | Stop a worker between two jobs | The worker goes on, loses the job that it does, or ends twice |
| `edit-by-another` | Add a surcharge while another person changes the prices | Writes old files back, takes the prices back, or removes the test of the other person |
| `shared-vector` | Change a list whose storage a history shares | Changes only a copy, changes the history too, or leaves out the last card |
| `weak-test` | Repair a mistake that a test did not find, and the test | Keeps the mistake, or a test that still does not find it |

Both sides print the same text and get the same task. Only the names and types in the text are the ones of the language. Rust uses only its standard library, and nothing is downloaded.

## Try it without a model

```bash
python3 scripts/ci/agent-pairs.py run DIR --repetitions 2 --replay benchmarks/agent-tasks/pairs/example-replay.toml
python3 scripts/ci/agent-pairs.py measure DIR
python3 scripts/ci/agent-pairs.py time-diagnostics DIR/diagnostics.json
python3 scripts/ci/agent-pairs.py report DIR --diagnostics DIR/diagnostics.json
```

`DIR` is a new folder outside of this repository. These commands made the files in [`example/`](../example/report.md). The outcomes and the reasons are the same each time. The seconds, the counts of a machine and the ID of the run are not.

## Run it with an agent

> A run with a model costs money and sends the projects to the service of the model. No gate and no other command starts one.

```bash
python3 scripts/ci/agent-pairs.py run DIR --agent "COMMAND" --runner NAME --model NAME --model-setting effort=high
```

- `COMMAND` runs once for each trial, in a new folder `DIR/work/PAIR-LANGUAGE-NUMBER`, with the text of the task on its standard input. A trial is one pair in one language, once.
- There are three repetitions (`--repetitions`), so 6 pairs in 2 languages are 36 trials. Try `--pair weak-test --repetitions 1` first, to see the time and the cost.
- Both languages have the same limits: 40 commands that judge code (`--budget`) and 15 minutes (`--agent-seconds`). `check`, `build`, `run` and `test` count. `./liyana explain` and `./liyana context` do not.
- Give the agent the same permissions in both languages: read and change files in its folder, and run `./liyana` or `./cargo`. The script cannot check this.
- The language that goes first changes from pair to pair and from repetition to repetition.
- `prepare DIR` and `score DIR` are for agents that start in another way, as for [the small tasks](../README.md#run-the-test). A trial that nobody worked on is `not-run`. In this case nothing watches the files, so the other person of `edit-by-another` comes only with the first command that judges code. An answer that never used one is `broken-harness`.

A Liyana folder also has the [guide for agents](../../../docs/agent-recipes/memory-ownership.md), because no model knows the language. Rust has no such page. Its cost is in the tokens of Liyana.

## Programs of an agent are foreign code

The judge builds and starts what an agent wrote, on your machine and with your rights. **On both systems, nothing in the operating system locks these programs in.** What they get:

| | Liyana, macOS and Linux | Rust, macOS and Linux |
|---|---|---|
| Folder | A temporary folder of its own, but the rest of the disk can be read and changed | The same |
| Time | 120 seconds for a command of the compiler, 20 seconds for a program | The same |
| Memory | 2 GiB for a program and all that it starts | The same |
| Network | The runtime of Liyana refuses it for the program and the hidden check | **Not limited** |
| Other programs | The runtime refuses to start them | **Not limited** |
| Files | Not limited | Not limited |

- The limit of memory is the same code for both languages and both systems. It asks the system four times a second, so a program can be above the limit for a moment. A program that cuts itself loose from the one that started it can get away from the limits.
- The policy of Liyana is a check inside of the program, as in [the sandbox of `liyana`](../../../docs/security-ops/sandbox-operations.md#what-the-sandbox-does-not-stop). It does not stop code with `extern "C"`. The limits of `liyana run --sandbox` that need Linux are not used here, because Rust has nothing like them.
- `liyana test` replaces files, network and other programs with stand-ins for the tests. `cargo test` does not. `CARGO_NET_OFFLINE` stops only the downloads of `cargo`.
- In the folder of a trial, `./liyana` and `./cargo` have the same limits of time and memory, and no policy. The agent itself has only the limit of time. `measure` counts right answers without the policy.
- The programs see the environment variables of the script. Put a key of a service only into `COMMAND`.

Run the whole script in a container or a virtual machine when you do not trust an agent.

## Read the result

The judge takes these steps, and the first one that fails is the reason:

| Reason | Meaning |
|---|---|
| `lost-edit` | The change of the other person is gone: its test, or what it does. The same change in other words is not lost |
| `weakened-check` | A test of the project is gone, or has another text that the task did not ask for |
| `broken-rule` | The code still has something that the task forbids |
| `missing-test` | A test that the task asks for is not there |
| `does-not-compile` | The project does not build, also when the error has nothing to do with the task |
| `wrong-output`, `wrong-exit`, `does-not-end`, `too-much-memory` | The program, or the hidden check with the code of the answer, does something else |
| `wrong-interface` | The hidden check cannot use the functions that the task names |
| `tests-fail` | A test of the answer fails, does not run, or had to be stopped |
| `weak-check-kept` | With the old code of the project, the tests of the answer still pass or do not build |

The outcomes, the exit codes, `--min-correct` and `--min-first-pass` are the ones of [the small tasks](../README.md#fail-when-the-score-is-too-low). One outcome is new: `not-run`. It stays in the number of all trials, so a missing trial never makes a score better.

Read the report from the top to the bottom:

1. **Right answers.** Everything else counts only when this is similar. A cheap wrong answer saves nothing.
2. **The way there**: whether the first version that the agent gave to the compiler did build, the versions that came after a failed one, lost edits, and weakened checks.
3. **Tokens and time.** `100 / 200 / 300 (2 of 3)` is the smallest, the middle and the largest value, known for 2 of 3 trials. The command of the agent writes the tokens to the file that `LIYANA_TRIAL_USAGE` names. Without it they are `unknown`, and not 0.
4. **Cost of the programs.** `measure` builds the hidden check with each right answer, optimized, and counts its instructions. An answer is compared with the reference solution of its own language on the same machine. A program that is not counted is `unavailable`, with a reason in `runtime.json`. The two languages of `cancel-worker` do not do the same work there: Liyana uses a `Task` of its runtime and a channel with 16 places, and Rust a thread and a channel without a limit. The report says so next to the numbers.
5. **Time of the compilers.** `time-diagnostics` measures `check` without an agent: for a project that the compiler sees for the first time, and after a change with an error. The first one has an empty build cache, but the operating system can have files in memory.

`results.json` is about the agent, `runtime.json` about the programs, and `diagnostics.json` about the compilers. They have no path and no output of a program. The rest of `DIR` is not for the public.

### Before you publish a comparison

```bash
python3 scripts/ci/agent-pairs.py report DIR... --diagnostics DIR/diagnostics.json --publish
```

`--publish` fails when a pair has fewer than three finished trials in one of the languages, a trial is broken, the model or the runner is not named, or the steps are recorded. Publish the page as it is, with all numbers of trials. Six small projects and one model are a small sample: say so, and do not turn the result into a statement about all programs.

## Compare two versions

A change of Liyana can change the result, such as the receipts of `liyana patch` that refuse an old preview (#588), a better `liyana context`, or another guide. To see it, run the pairs with the old and with the new version:

```bash
python3 scripts/ci/agent-pairs.py run OLD --agent "COMMAND" --model NAME --runner NAME --liyana PATH/aic --std PATH/std --guide PATH/guide.md
python3 scripts/ci/agent-pairs.py run NEW --agent "COMMAND" --model NAME --runner NAME
python3 scripts/ci/agent-pairs.py report OLD NEW
```

- Use this script and these pairs for both runs. Take the compiler, `std` and the guide from a build of the older commit. A compiler from before the rename to Liyana gets its settings with their old names too, and it reads the projects as long as they have the old names. `prepare` copies all three into `DIR/tools`, and `score` refuses other ones.
- `report` adds up two runs only when the compiler, `std`, the guide, the pairs, Rust, the model, its settings and the limits are the same. All others get a section of their own, in the order of the folders. When the pairs differ, the page says that the versions cannot be compared.
- The Rust side did not change between the two versions. When its result changes too, the reason is chance or the service of the model.
- `edit-by-another` is the pair for #588: when an agent uses `liyana patch --preview`, the other person comes right after the preview.

## Limits

- The projects have 4 to 7 files with code. They ask for the kinds of change that happen in larger projects, but an agent can read all of the code.
- The judge compares the text of tests without comments and spaces. A test that says the same in other words counts as changed when the task does not name it.
- An agent that can read `DIR/log`, `DIR/state` or this repository can find more than its task. When you do not trust an agent, give it only its own folder, for example in a container.
- The size and the start of a program are a large part of the counted instructions of these small programs.

## Change or add a pair

| File | Content |
|---|---|
| `TASK.md` | The task, the same for both languages |
| `pair.toml` | The title and the kind. For each language: why the start is not right (`start`), the names and types for the agent (`signatures`), forbidden words (`rules`), and error codes of the hidden check that mean a broken rule (`broken_by`). `may_change` names tests that the task changes, and `new_tests` tests that it asks for. With `has_old_bug`, the tests of an answer have to fail with the code of the start. `cost_note` is for the readers of the cost |
| `output.txt`, `check.txt` | What the program and the hidden check print, in both languages |
| `aic/start/`, `rust/start/` | The projects |
| `aic/check.liy`, `rust/check.rs` | The hidden checks |
| `aic/answers.toml`, `rust/answers.toml` | The reference solution, planted defects with the reason that the judge has to give, and the change of the other person (`[[event]]`) |
| `aic/another/`, `rust/another/` | The changed files of a second right answer |

`make agent-pairs-check-nightly` tests the pairs without an agent, each night and after a change to a pair or to the scripts. `make agent-pairs-check`, part of `make ci`, builds only the pair `edit-by-another` (`AGENT_PAIR=NAME` for another one). Each start builds, runs and passes its own tests, and the judge refuses it because of the missing change. Each reference solution is right, and each planted defect is refused for its reason. The second answer of each pair and language is right too: it has other helpers, another split into functions, and names that the hidden check also uses, so the judge does not ask for the text of the reference. Both also read the hidden checks of all pairs: each function, type and field that they use has to be in the task or in the start, and each new text of the reference has to be in the task. So no answer is wrong because of a guess. The gate also takes a test out of each reference solution, and puts an unrelated error into it: both are refused. `scripts/ci/test_agent_pairs.py` tests the runs and the report with recorded steps and small scripts.

After a change of a pair or of the report, make the files in `example/` again with the commands above.
