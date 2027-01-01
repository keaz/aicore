# Tasks for the test with AI agents

Can an AI agent write Liyana programs that follow the memory rules, with the [guide for agents](../../docs/agent-recipes/memory-ownership.md) and the compiler as its only help? Each file in this folder is one small task. `scripts/ci/agent-tasks.py` gives the tasks to an agent and records for each one whether the result is right, and how many versions of the program did not compile. The test is part of [MEM-T18](../../docs/prod-readiness/ownership-implementation-plan.md#317-mem-t18-production-gate). It runs by hand, because it needs a model.

To compare Liyana with Rust, use the [pairs of projects](pairs/README.md): an agent makes the same change in both languages.

## Run the test

```bash
python3 scripts/ci/agent-tasks.py run DIR --agent "COMMAND"
```

- `DIR` is a new folder outside of this repository, so that the agent does not find the examples and the answers.
- `COMMAND` is a shell command that starts the agent. It runs once for each task, in the folder `DIR/tasks/NAME`, and gets the text of the task on its standard input. It has 15 minutes (`--agent-seconds`). Let the agent run `./liyana` and change `task.liy`, and nothing else.
- `--task NAME` runs only this task. It can be there more than once. Try one task first, to see the time and the cost.
- To start the agents in another way, use `prepare DIR`, let one agent work in each folder of `DIR/tasks/` with the text in `TASK.md`, and then use `score DIR`.
- `--model`, `--runner` and `--model-setting effort=high` say what works on the tasks. Without them the record of the run has `"unknown"` there.

A folder has the text, the guide, the start file `task.liy` and a compiler `./liyana`. This compiler keeps a copy of `task.liy` for each command in `DIR/log/NAME/`, so the versions that did not compile can be read later.

## Read the result

```text
  right branch-move        1 times errors  E1277
  WRONG store-map          2 times errors  E1277 / E1204
        does not compile: E1277
agent-tasks: E1277 in 2 tasks: branch-move, store-map
```

- *right*: the program compiles with the code of the check in place of its `main`, prints what the check expects, ends within 20 seconds, and leaves no memory and no handle open.
- *times errors*: how many versions of the program did not compile. Two commands for the same version count once, and the errors of the start file do not count.
- A code that shows up in two or more tasks needs a look: read the versions in `DIR/log/`, find the cause, and correct a message or the guide, or list it as a limit.

## Fail when the score is too low

Without a minimum, `run` and `score` only report: wrong answers are no failure. The last line of the output says so, and `results.json` has the verdict `report-only`. With a minimum they fail:

```bash
python3 scripts/ci/agent-tasks.py run DIR --agent "COMMAND" --min-correct 95% --min-first-pass 80%
```

- `--min-correct`: right answers.
- `--min-first-pass`: right answers without a version that did not compile. Only the versions that `./liyana` saw count.
- Both are a part of **all** tasks of the run, also of those without an answer. The comparison does not round: 28 of 29 is 96.55 %, and it does not reach `97%`. The percentages in the output and in `results.json` are rounded down, so only a complete result is 100.

| Exit code | Verdict | Meaning |
|---|---|---|
| 0 | `report-only`, `reached` | There is no minimum, or the run reaches each one |
| 1 | `not-reached` | The agent did not reach a minimum |
| 2 | | The command line is wrong. Nothing ran, and `results.json` did not change |
| 3 | `broken` | A task or the test itself is broken, so this is no score of an agent. This is also so without a minimum |

Each task has one outcome:

| Outcome | Reason |
|---|---|
| `right` | |
| `wrong` | `does-not-compile`, `does-not-end`, `wrong-output`, `wrong-exit` (also for memory that the program leaves), `no-end-line`, `changed-start` (code of *Keep* is gone), `no-answer` |
| `broken-task` | `right-answer-fails`: the right answer of the task does not pass its own check. `changed-task`: the file of the task is another one than in `prepare` |
| `broken-harness` | `compiler-fails`: not even a small program compiles and runs. `compiler-crash`, `compiler-timeout`: the compiler gave no answer for a version of the program. `agent-failed`: the agent ended with an error, never used `./liyana` and changed nothing. `broken-log`, `no-access`: a file of the run cannot be read |

A task is never left out:

- An empty or a missing `task.liy` is a wrong answer, with `"answer": "empty"` or `"missing"`.
- An agent that runs out of time has `"end": "stopped"`. What is in `task.liy` then is its answer, and it can be right.
- `interrupted_compiler_calls` counts the commands of `./liyana` that were stopped.
- A run without tasks is `broken` with the problem `no-tasks`. So is one with another compiler or library than in `prepare` (`changed-compiler`), or with a `run.json` that `prepare` did not write (`broken-manifest`).

## The record of a run

`DIR/run.json` says what the run is made of, and `DIR/results.json` has this and the results. Both have a `schema_version`; it is 1. `scripts/ci/agent_task_record.py` has the format.

- `run`: the ID of the run and the date; the version, the Git revision and the SHA-256 of the compiler, of `std`, of the guide and of the tasks, and of each task file; the runner, the model and its settings. `changed` says that files differed from the revision. A compiler from `--liyana` has the revision `"unknown"`.
- `minimum`, `score`, `verdict` and `problem`: the result.
- `trials`: for each task the outcome, its reason and error codes, `first_pass`, the state of the answer, the commands of `./liyana`, the errors of each version, and in `agent` the start, the seconds, the end and the exit code of the agent.

`"unknown"` is not 0. The numbers `tool_calls`, `input_tokens` and `output_tokens` are known only to the program that runs the agent. It can write them as JSON to the file that the variable `LIYANA_TRIAL_USAGE` names, or after `prepare` to `DIR/usage/NAME.json`: `{"tool_calls": 12, "input_tokens": 90000, "output_tokens": 1800}`. A missing number stays `"unknown"`.

Both files can become public. They have no path, no command and no output of a program, and `--model`, `--runner` and `--model-setting` accept only short names and numbers. The rest of `DIR` is not for the public: the output of an agent can have anything in it.

**A manifest that no agent can change.** An agent that can write to `DIR` could take a task out of `run.json`. `run` uses the list that it had before it started the first agent. Between `prepare` and `score`, keep a copy at a place that no agent can reach, and give it to `score`:

```bash
python3 scripts/ci/agent-tasks.py prepare DIR
cp DIR/run.json SAFE/run.json
python3 scripts/ci/agent-tasks.py score DIR --manifest SAFE/run.json --min-correct 95%
```

This protects the list of tasks, the tasks, the compiler and the library. It does not protect `DIR/log` and the answers of other tasks. When you do not trust an agent, give it only its own folder, for example in a container.

**Find the cause of a failure.** Keep `DIR`; `score` changes only `results.json` and `problems/` in it, so you can score it again.

| File | Content |
|---|---|
| `problems/NAME.txt` | What was wrong, with the output of the program |
| `tasks/NAME/task.liy` | The answer |
| `tasks/NAME.txt` | What the agent printed |
| `log/NAME/001.json` | The first command of `./liyana`, its exit code, and the version of the answer at that time |
| `trials/NAME.json` | When the agent started, how long it worked, and how it ended |

## Results

On 2026-12-24 the model Sonnet 5.6 worked on all 27 tasks, one agent for each task, with the guide and the compiler only. All 27 answers were right, and 26 of them had no version that did not compile. The two versions of `from-rust` with errors (`E1001`, `E0001`) had extra lines that the agent had added to `main` for a test of its own. No answer had a mistake against the memory rules. A task took 20 to 160 seconds and about 100,000 tokens, nearly all of them for what the agent reads before it starts. The tasks `ask-the-stock` and `cache-for-caller` came on 2026-12-25 and `keep-promise` on 2026-12-26, and no agent has worked on them yet.

Each agent also wrote what it had missed. What two or more agents named was corrected:

| What was missing | Tasks | Correction |
|---|---|---|
| What `map.get`, `map.entries`, `vec.pop`, `vec.last`, `vec.set` and `vec.take_at` return | `enum-with-map`, `generic-stack`, `keep-parameter`, `part-of-drop-value`, `take-from-vector`, `undo-moves` | guide: table of library calls |
| Loops, `?` and `let .. else` | `channel-end`, `early-return`, `loop-update`, `pass-file` | guide: a program with all of them |
| An element of a vector behind a `RefMut`, and passing a `RefMut` on | `change-for-caller`, `change-the-best`, `two-accounts` | guide |
| A handled panic still writes its message to standard error | `failed-orders`, `lock-after-panic`, `task-that-panics` | guide |
| The help did not name the way that fits: `E1266` for a parameter, `E1277` for a function of the program, `E1372` | `change-for-caller`, `needless-close`, `no-share` | the three help texts |
| `return`, `break` and `?` also end files and run `drop` | `drop-or-complete`, `early-return` | guide |
| A change never reaches a copy | `shared-vector`, `undo-moves` | guide |
| The parts of a value with one owner can move into a new value | `branch-move`, `enum-with-map` | guide |
| What a guard is, and how to get the value out of a lock | `lock-after-panic`, `tasks-share-map` | guide: a program with a lock, tasks and a channel |
| `liyana context` lists callers and dependencies of functions with the same name in other modules | `take-from-vector`, `undo-moves` | open, a defect of the tool |

## The tasks

| Task | Rule |
|---|---|
| `store-map` | A field that keeps a map takes it, so read the map first |
| `pass-file` | A function that only writes to a file does not take it, and nothing has to close it |
| `keep-parameter` | A function that starts to keep a parameter changes its callers; a `for` loop takes a vector of maps |
| `needless-close` | A map closes by itself |
| `take-from-vector` | A map leaves a vector only with `vec.take_at` or `vec.swap_remove` |
| `loop-update` | A map that a function takes and returns goes through a loop |
| `branch-move` | A move in one branch counts after the `if` |
| `enum-with-map` | A pattern moves the payload out of the value |
| `closure-map` | A closure takes the map that it uses |
| `part-of-drop-value` | A value with a `drop` method keeps its parts |
| `drop-order` | A value ends with its block |
| `drop-or-complete` | `drop` runs always, and nobody calls it |
| `early-return` | A file closes on every way out |
| `shared-vector`, `undo-moves` | A change of a vector does not change its copies |
| `no-share` | The last use hands a value over |
| `keep-promise` | A promise about costs stays, and the function does its work without new memory |
| `tree-remove` | Trees with `Box` |
| `generic-stack` | A generic function that works for a type with one owner |
| `channel-end` | A channel ends with its last sender |
| `tasks-share-map` | Tasks share a map through a `Mutex` |
| `from-rust` | Nothing needs a `&`, a `.clone()` or a lifetime |
| `change-for-caller` | A function with a `RefMut` parameter changes the value of its caller, and not its copies |
| `ask-the-stock` | A function that only answers a question does not insert into the map of its caller |
| `cache-for-caller` | A function that fills a map of its caller takes it as a `RefMut` |
| `two-accounts` | All elements of a vector count as one place, so one reference ends before the next one starts |
| `change-the-best` | A function returns no reference, and a returned element is a copy |
| `failed-orders` | `panic.catch` goes on after a panic, and its closure changes nothing outside |
| `task-that-panics` | A panic in a task ends only this task |
| `lock-after-panic` | A lock that a panic opened is marked, and its value can be half changed |

## Change or add a task

A task is one Markdown file with these sections:

- *Task*: the text for the agent, and what the program prints with the `main` of the start file.
- *Start*: the start file. The check replaces everything below its last comment line.
- *Check* and *Output*: the code that replaces it, and what it prints. The agent does not see them. A check calls the functions with other values than the example, and more often.
- *Keep* (not in each file): code that must still be in the answer.
- *Answer*: a right answer.
- *Mistake*: wrong answers that the rule makes likely, each with a part of the message that the check has to give for it.

`make agent-tasks-check`, part of `make ci`, tests the tasks without an agent: the answer is right and prints the example, the start file is not right, and each mistake is found. It also tests the script itself, with small scripts in the place of an agent (`scripts/ci/test_agent_tasks.py`). It needs no model and no network. When a rule of the language changes, this gate shows which tasks have to change.
