# Counts of Memory Operations

`aic run --count-memory` counts what a program does with its heap memory: how many blocks it asks for, how many bytes it copies, and how often it counts a reference. The numbers are exact and the same in each run of a program that does the same work, so two reports can be compared. Use them to find out why a program is slow or uses much memory, and to see that a change of the source has the effect that you want.

The counts do not measure time. A program that counts is slower than a normal one. Measure its speed with a normal build.

A test can have a limit for the bytes that it requests: [`#[allocation_limit(80)]`](memory.md#allocation_limit).

In this repository `make memory-counts` compares the counts of some programs with reviewed ones, see [Counts gate](../verification-quality/memory-gates.md#counts-gate).

- [Get a report](#get-a-report)
- [What the numbers mean](#what-the-numbers-mean)
- [Where the operations are](#where-the-operations-are)
- [What a report has](#what-a-report-has)
- [Reports that are not complete](#reports-that-are-not-complete)
- [What is not counted](#what-is-not-counted)

## Get a report

```bash
aic run --count-memory main.aic                                  # writes memory-counts.json
aic run --count-memory --count-memory-output /tmp/a.json main.aic
aic build --count-memory main.aic -o app && ./app                # writes memory-counts.json
AIC_COUNT_MEMORY_OUTPUT=/tmp/a.json ./app
```

- The report is a file. It is never mixed with the output of the program, and the program prints the same as without the option.
- A program from `aic build --count-memory` writes to the path in the variable `AIC_COUNT_MEMORY_OUTPUT`. Without the variable it writes `memory-counts.json` in the folder where it runs. The program does not see the variable, and the programs that it starts do not get it.
- The option works with each optimization level, for programs (`exe`) and for libraries (`lib`). A library counts when the program that uses it runs, and it writes to `memory-counts.json` too.
- `aic run` prints a line to the standard error when the [report is not complete](#reports-that-are-not-complete). The exit code stays the one of the program.
- The option is not for object files, `wasm32`, Windows and builds of a workspace, and not together with `--check-leaks`, `--asan`, `--tsan` and `--profile`. These end with exit code 2.
- With `--count-every-copy` the report has the counts of a program that never borrows and never moves a value.

A normal build has nothing of this: no counters, no calls and no names of them.

## What the numbers mean

A *block* is one piece of heap memory: the buffer of a `Vec`, the bytes of a `String`, a `Box`, the environment of a closure and so on. Each block has a count of its owners, see [Memory](memory.md). The names below are the names of the operations.

| Operation | What it counts |
|---|---|
| `allocate` | Requests for memory (`count`) and their `bytes`: new blocks, and what the runtime needs for itself. |
| `reallocate` | A block that had one owner got another size. Its contents moved, and nothing else has to be done for them. A `Vec` or a `Map` that grows does this. The count is the same when the system can give the block its new size without a move. |
| `copy` | The contents of a block were written a second time, when their number is known only at run time: the elements of a vector or the bytes of a text. Each source is one copy, so `a + b` has two. |
| `detach` | A write found another owner, so it made a block of its own first. |
| `retain` | A value got one more owner: `local` for a block of one thread, `atomic` for a block that several threads can use, `owner` for a value with a handle or a `drop` method, an `Arc`, a channel and the like. |
| `release` | An owner ended, with the same three kinds. `last` is how many of the `local` and `atomic` ones ended their block. |
| `free` | A block went back to the allocator, after its last `release` or because of a `reallocate`. Memory of the runtime for itself is not in this number. |
| `check_unique` | A write asked whether its block has one owner (`count`), and how often the answer was yes (`unique`). |
| `cross_thread` | A value went to another thread: `marked` blocks that several threads can use after that, so their counts need atomic operations, and `copied` blocks. |
| `bookkeeping` | How much of `allocate` is memory of the runtime for itself: for example its tables of tasks and channels, the list that it needs to release a very deep value, or the output that `aic test` keeps. |
| `static_data` | A `retain` or `release` of a value in the program file, like the text `"abc"`. It changes no count. |

Some rules follow from this:

- `bytes` of a block are the bytes of its contents. A block has 16 more in front of them, and the allocator can round the size up.
- `bookkeeping` is a part of `allocate`, so do not add the two. The blocks of the program are `allocate` without `bookkeeping`. Each program has some `bookkeeping` before `main` starts.
- The first owner of a new block is part of `allocate`. It is no `retain`.
- `allocate.count - bookkeeping.count + reallocate.count - free.count` is the number of blocks that are still there at the end. A program that ends normally has 0, apart from values that live until the end of the process.
- An element of a vector or the contents of a `Box` have a size that the type gives. Writing one is no `copy`. So a write to a shared `Box` has a `detach` and an `allocate`, and no `copy`.
- A write to a vector can ask twice: whether to detach, and whether the elements can move to the new block. So `check_unique.count` can be larger than the number of writes.
- The counts are what the program asks for. In an optimized build LLVM removes some pairs of `retain` and `release` from a normal program. They are still counted here, so the counts do not depend on the optimization level.

### An example

[`examples/core/memory_counts.aic`](../../examples/core/memory_counts.aic) fills a vector, gives it a second name and changes that one:

```aic fragment
let mut values = vec.new_vec_with_capacity(10);   // allocate: 1 block, 80 bytes
for number in 1..=8 {
    values = values.push(number);                 // check_unique: yes, nothing is copied
};
let mut next = values;                            // retain: 1, local
for index in 0..8 {
    next = next.set(index, values[index] + 1);    // the first write: detach, allocate, copy 64 bytes
};
```

The function `sum` in this program only reads its vector. It borrows it, so the calls count nothing.

## Where the operations are

`places` has the operations of each place in the source. This is a part of the report for the example:

```json
{"place": {"module": "examples.core.memory_counts", "file": "memory_counts.aic", "line": 36, "column": 16, "function": "main", "origin": "source"},
 "counts": {"allocate": {"count": 1, "bytes": 80}, "copy": {"count": 1, "bytes": 64}, "detach": {"count": 1}, "release": {"local": 1, "atomic": 0, "owner": 0, "last": 0}, "check_unique": {"count": 9, "unique": 7}},
 "counts_while_unwinding": {}}
```

- A place has only the operations that happened there. It has the sum of all its runs, so a place in a loop can have large numbers.
- The place of an operation is the innermost expression or statement that needs it. Work of the runtime and of functions that the compiler writes for a type, for example to release all parts of a struct, belongs to the place that causes it.
- A function has places of its own, also a function of `std` or of a package. The place that calls it does not have their operations too.
- `origin` says what kind of place it is: `source` for an expression or a statement, `scope_end` for the end of a block, where the locals end, and `entry` for the start of a function.
- `file` starts at the folder of the project, so it is the same on each computer. A file of `std` starts with `std/`, and a file of another package with the name of the package, such as `util/src/half.aic`.
- A generic function has the same places for all types that it is used with.
- What a task does outside of its closure belongs to the place that starts the task.
- What runs while a panic leaves functions belongs to the place of the panic, in `counts_while_unwinding`. Only `drop` methods have places of their own then.
- The places together with `unattributed` are exactly the numbers in `counts` and `counts_while_unwinding`.
- `unattributed` has the operations without a place: what the runtime does before and after `main`, the frame of an `async fn main`, and the threads that the runtime starts for itself, for example for asynchronous reads from a socket.

To find the most expensive places, sort them by the operation that you look for:

```bash
jq -r '.places[] | [.counts.copy.bytes // 0, "\(.place.file):\(.place.line):\(.place.column)"] | @tsv' memory-counts.json | sort -rn | head
```

Compare two reports by `module` and `function` when lines moved between them.

## What a report has

The schema is [`memory-counts.schema.json`](../agent-tooling/schemas/memory-counts.schema.json). `schema_version` is `1.1`. A later version `1.x` can have more fields. The names and meanings of the fields stay in all of them.

```json
{
  "kind": "aicore_memory_counts",
  "schema_version": "1.1",
  "build": {"input": "main.aic", "input_fingerprint": "…", "code_fingerprint": "…", "compiler_version": "0.1.0", "revision": null, "target": "aarch64-macos", "profile": "program", "opt_level": "O0", "count_every_copy": false},
  "overflowed": [],
  "complete": true,
  "incomplete_reasons": [],
  "counts": {
    "allocate": {"count": 3, "bytes": 165},
    "…": {}
  },
  "counts_while_unwinding": {"…": {}},
  "unattributed": {"counts": {"…": {}}, "counts_while_unwinding": {}},
  "places": []
}
```

- `counts` has the operations of the program, and `counts_while_unwinding` those that run while a panic leaves functions: the releases of their values, and what their `drop` methods do. Both have every operation, also with 0. The work of a panic is apart because a normal run does not have it.
- `unattributed` and `places` say [where the operations are](#where-the-operations-are).
- `build` says what was built. It has the path of the source, and no text and no value of the program.
  - `input_fingerprint` is a SHA-256 of the source of the program, its packages and `std`. Two reports with the same one are from the same source, also in different folders.
  - `code_fingerprint` is a SHA-256 of the generated code, without its debug information, and the runtime. When only this one differs, the compiler changed.
  - `revision` is the commit that is checked out in the project, or `null` without git. Files can have changes that are not in the commit, so compare the fingerprints.
  - `target`, `profile` (`program` or `library`), `opt_level` and `count_every_copy` are the options of the build. Compare only reports that have the same ones.

## Reports that are not complete

`complete` is `true` when every operation of the run is counted with its exact number. Else `incomplete_reasons` says why:

| Reason | What happened |
|---|---|
| `interrupted` | The program did not come to its end: a signal, a crash, no more memory or stack. The counts and places are `null`. The report exists from the start of the program and says this until the program ends. |
| `threads_running` | Other threads still ran at the end, for example a task that nobody joined. The counts have what happened until then. |
| `overflow` | A number is larger than 9223372036854775807. The report has that number there, and `overflowed` has the name, for example `counts.copy.bytes`. |

A program that calls `exit` or ends with a panic is complete: the counts say what it did until then. Blocks that were still in use then have no `free`.

All threads add to the same counters, so nothing is lost when a thread ends.

When the report cannot be written, the program prints a line that starts with `AICore runtime: cannot write` to the standard error and runs as always.

## What is not counted

- The stack and the registers. A struct, a tuple or an `Int` has no block of its own.
- Memory that C code gets itself, and what the libraries of the system do inside, for example OpenSSL.
- Threads, files and sockets. They cost much more than a block, but they are no memory operations.
