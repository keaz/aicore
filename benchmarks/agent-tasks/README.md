# Tasks for the test with AI agents

Can an AI agent write AICore programs that follow the memory rules, with the [guide for agents](../../docs/agent-recipes/memory-ownership.md) and the compiler as its only help? Each file in this folder is one small task. `scripts/ci/agent-tasks.py` gives the tasks to an agent and records for each one whether the result is right, and how many versions of the program did not compile. The test is part of [MEM-T18](../../docs/prod-readiness/ownership-implementation-plan.md#317-mem-t18-production-gate). It runs by hand, because it needs a model.

## Run the test

```bash
python3 scripts/ci/agent-tasks.py run DIR --agent "COMMAND"
```

- `DIR` is a new folder outside of this repository, so that the agent does not find the examples and the answers.
- `COMMAND` is a shell command that starts the agent. It runs once for each task, in the folder `DIR/tasks/NAME`, and gets the text of the task on its standard input. It has 15 minutes (`--agent-seconds`). Let the agent run `./aic` and change `task.aic`, and nothing else.
- `--task NAME` runs only this task. It can be there more than once. Try one task first, to see the time and the cost.
- To start the agents in another way, use `prepare DIR`, let one agent work in each folder of `DIR/tasks/` with the text in `TASK.md`, and then use `score DIR`.

A folder has the text, the guide, the start file `task.aic` and a compiler `./aic`. This compiler keeps a copy of `task.aic` for each command in `DIR/log/NAME/`, so the versions that did not compile can be read later.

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

`DIR/results.json` has the same data.

## Results

On 2026-12-24 the model Sonnet 5.6 worked on all 27 tasks, one agent for each task, with the guide and the compiler only. All 27 answers were right, and 26 of them had no version that did not compile. The two versions of `from-rust` with errors (`E1001`, `E0001`) had extra lines that the agent had added to `main` for a test of its own. No answer had a mistake against the memory rules. A task took 20 to 160 seconds and about 100,000 tokens, nearly all of them for what the agent reads before it starts. The tasks `ask-the-stock` and `cache-for-caller` came later, on 2026-12-25, and no agent has worked on them yet.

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
| `aic context` lists callers and dependencies of functions with the same name in other modules | `take-from-vector`, `undo-moves` | open, a defect of the tool |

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

`make agent-tasks-check`, part of `make ci`, tests the tasks without an agent: the answer is right and prints the example, the start file is not right, and each mistake is found. When a rule of the language changes, this gate shows which tasks have to change.
