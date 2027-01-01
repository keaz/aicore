# Memory Gates (MEM-T14)

*For contributors to the compiler.*

The compiler decides where a value is freed, which names only borrow it, and which use takes it over. A mistake there is a use after free in a program that is correct. These gates look for such mistakes, and for data races in the runtime.

## What each gate finds

| Gate | Programs | Finds | Does not find |
|---|---|---|---|
| `make examples-leak-check` | every example, three builds | leaks, open handles, double releases; output that differs between the builds | a wrong read that does not change the output |
| `make examples-asan-check` | every example, `--asan` | each read and write of a released block, also when the output is right; accesses outside of a block | leaks; a wrong value in memory that is still valid |
| `make examples-tsan-check` | every example that can start a thread, `--tsan` | two threads that use the same memory without a lock | atomic steps in a wrong order |
| `make memory-fuzz` | 200 random programs with fixed seeds, and 100 that can panic, three builds, and some of them in two normal builds | all of the first two rows, in combinations that nobody wrote by hand; a wrong result of a normal build | mistakes of forms that the generator does not write |
| `make memory-soak` | an HTTP server, 100,000 requests to each of two builds | memory that grows with the requests; one open handle or block among all requests; wrong answers | a leak of less than about one byte for each request that `--check-leaks` does not know |
| `make memory-speed` | seven programs with many calls, loops, closures and vectors, `--release` | a wrong output; more than 20% more instructions or, on macOS, cycles than the baseline | other programs; a loss that takes less than 20%; a loss on a machine without a baseline |
| `make memory-counts` | 13 programs with a fixed input, `--release` | each block, byte, copy and reference more than in the reviewed counts, with its place in the source; it only warns | work that is no memory operation; programs that no part of `benchmarks/memory/` is like |
| `make ownership-check` | the same 13 programs, and with `AGAINST` all modules of `std`; it only reads their source | a new second owner in a loop, an answer that nobody knows any more, and each other operation that a function can do now, with its place; it only warns | how often a place runs; work that is no memory operation |
| `make cached-builds` | 40 examples, one or more for each part of the language that makes code of its own kind, in debug and in release builds | a program from [the build cache](../cli-contract.md#the-build-cache) that is not byte for byte the one of a clean build; an object that a build makes again without a need; [a build after a change](#a-build-after-a-change) that takes too long; a program in parts that does something else than the whole one | what a build uses again after a change: `tests/build_cache_tests.rs` has this |
| `make test-tsan` (nightly) | the tests that start threads, with ThreadSanitizer | as `examples-tsan-check` | as `examples-tsan-check` |
| `make memory-fuzz-nightly` | 100,000 random programs | as `make memory-fuzz` | as `make memory-fuzz` |
| `make cached-builds-all` (nightly) | every example that builds | as `make cached-builds` | as `make cached-builds` |
| `make memory-soak-nightly` | the same server, 1,000,000 requests to each build | as `make memory-soak` | as `make memory-soak`, below about 0.1 bytes for each request |

The first nine are part of `make ci`.

**Levels.** A build with a check (`--check-leaks`, `--asan`, `--tsan`, `LIYANA_CHECK_PROOFS=1`) has `-O0`, because an optimizer can remove a wrong access before the check sees it. The normal builds in `examples-leak-check`, `memory-fuzz` and `cached-builds` have [the level of a debug build](../llvm-backend.md#optimization-levels-perf-t1), as a user has it: `-O1`, and `-O0` for a large program. So these gates also compare the two levels with each other. `memory-soak`, `memory-speed` and `memory-counts` name `--release`.

## Where the gates run

| Gate | Linux, each push (`ci.yml`, `memory-linux`) | Linux, each night (`nightly-fuzz.yml`) | macOS |
|---|---|---|---|
| the three example gates | yes | yes | `make ci` on a developer machine, and each night |
| `make memory-fuzz` | 300 programs | 50,000 programs in five parts | 300 in `make ci`, 50,000 in four parts each night |
| `make test-tsan` | no | yes | each night |
| soak test | 100,000 requests | 1,000,000 requests | 100,000 in `make ci`, 1,000,000 each night |
| `make memory-speed` | instructions; fails without a result | instructions; fails without a result | instructions and cycles, on a processor with a baseline. The machines of GitHub do not count, so the result there is "unmeasured" |
| `make memory-counts` | yes, also compared with the commit before | no | `make ci` |
| `make ownership-check` | yes, also compared with the commit before | no | `make ci` |
| `make cached-builds` | yes | every example | `make ci`, and every example each night |
| `make agent-tasks-check` | yes | no | `make ci` |
| `make agent-pairs-check` | one pair | all six pairs | one pair in `make ci`, all six each night |

- `memory-linux` is a job of its own, and each gate in it runs also when another one fails. Before, the gates were the last steps of `tests-linux-full`, and one failing test skipped all of them.
- GitHub starts the nightly workflow only for the files on `main`. `gh workflow run nightly-fuzz.yml` starts it at once. Each run has new random programs, because the first seed depends on the number of the run.
- To read the result: `gh run list --workflow nightly-fuzz.yml`, and `gh run view ID --log-failed` for a red one.

### What a full run is

The production gate (3.17 in the [ownership implementation plan](../prod-readiness/ownership-implementation-plan.md#317-mem-t18-production-gate)) needs seven full runs in a row, and at least one of them on GitHub. A full run tests one commit on Linux and on macOS. On each system, all of this is green:

- 50,000 random programs with seeds that no run had before
- the three example gates and `make test-tsan`
- the soak test with 1,000,000 requests to each of the two builds, with at most 5% more memory at the end and no open handle or block
- `make memory-speed` does not fail; on Linux on x86-64 it must measure and pass. "Skipped" and "unmeasured" are no evidence there
- the parser fuzz (only on Linux)

On GitHub this is one run of `nightly-fuzz.yml` in which all 12 jobs are green: nine with random programs, two with the other gates, and the parser fuzz. On local machines it is one `GREEN` of `nightly-local.sh` on each system for the same commit.

[The speed of whole programs](program-speed.md) is not on this list. It has a workflow of its own (`nightly-speed.yml`), because a slower program is no error of the memory. So a loss there does not start the row again, and a green run there adds nothing to it. When you compare the two, use the results of one commit: each report has its commit under `revision`, and the two workflows often start from different ones.

- **A failure starts the row again,** also when a new run stops the run later and GitHub shows it as "cancelled". Save the seed, and add a test for it.
- **A run that did not end does not count,** and does not start the row again when none of its jobs failed.
- **Repeat only a job that never started** because GitHub had no free machine: `gh run rerun ID --failed`. `repeat-lost-jobs.yml` does it by itself when nothing else failed in the run. A repeated job has the same seeds. A job that started and reached its time limit is a failure.
- For each run, write down the commit, the first and the last seed, the systems, and the lines of the gates that start with `memory-fuzz:`, `memory-soak:`, `memory-speed:`, `leak-gate:`, `address-sanitizer-gate:` and `thread-sanitizer-gate:`.

### Full runs on a local machine

`scripts/ci/nightly-local.sh COMMIT FIRST_SEED COUNT` does all steps of the nightly workflow in a clean checkout. A full run is one call on Linux and one on macOS, with 50,000 programs each. Take seeds that no run had: the nightly job uses 100,000 times the number of its run, so local runs start at 900,000,000.

```bash
scripts/ci/nightly-local.sh main 900150000 50000
```

| Last line | Meaning | Exit code |
|---|---|---|
| `GREEN` | All steps are green, and the memory speed was measured for this commit. | 0 |
| `GREEN without a measured memory speed: ...` | All steps are green, on a machine that needs no result, such as Linux on ARM. It counts for this system, but it says nothing about the speed. | 0 |
| `GREEN but no full run: ...` | Fewer than 50,000 random programs. It does not count. | 0 |
| `RED ...` | The steps that failed. On Linux on x86-64, `speed` also stands here when nothing was measured. | 1 |

The line `memory-speed:` has the result, the commit and the reason, for example `memory-speed: skipped at 1a2b3c4d: no baseline for Linux x86_64`. The script reads them from the report of this run. A report of an older run or of another commit does not count. When `make program-speed` fails, the script says so in a line with `NOTE`, and the last line does not change.

For the Linux half on a Mac, [Lima](https://lima-vm.io) starts a machine with 4 processors, 8 GB of memory, clang, valgrind and OpenSSL. It sees no files of the Mac, and the ports of its test servers stay inside:

```bash
limactl start --name=aicore-linux scripts/ci/nightly-linux-vm.yaml
git bundle create - main | limactl shell --workdir / aicore-linux bash -c 'cat > ~/aicore.bundle'
limactl shell --workdir / aicore-linux
```

In the machine, install Rust with [rustup](https://rustup.rs), then:

```bash
git clone --branch main ~/aicore.bundle ~/aicore
cd ~/aicore
scripts/ci/nightly-local.sh main 900100000 50000
```

- **It does not replace GitHub.** On a Mac with an Apple processor the machine is Linux on ARM (`aarch64`), and the runners of GitHub are `x86_64`.
- The script needs the OpenSSL that `pkg-config openssl` reports. Without it, programs with TLS do not build, and the TLS tests are left out.
- A half needs about 30 hours of processor time (60,000 programs, 1.8 s each), so about four hours on eight processors. With `LIYANA_GATE_JOBS=3 nice -n 10` in front of the call, it leaves room for other work.

**Atomic steps.** ThreadSanitizer calls every access to an atomic variable safe, also when the steps are in a wrong order. The slot tables of the runtime depend on such an order. `stale_handles_do_not_disturb_a_slot_that_opens_at_the_same_time` in `src/codegen/tests.rs` is a stress test for them. Add one like it when you change `state` in `AicSlotHeader`.

## The reference build

`liyana run --count-every-copy` is a hidden option. It turns off the three results of the analysis: which parameters are borrowed (`CallModes`), which names and captures are borrowed (`Borrows`), and what the last use of a value takes over (`LastUses`). Every copy is then counted, so no mistake in these results can reach the program. That makes its output the right one.

Values that hold a channel or a lock are the exception. The last copy closes the channel or lock, and the program can see that, so these values are borrowed and handed over as in the normal build. Otherwise a program that reads until its channel closes would wait for ever in the reference build. For these values, only the leak check and the sanitizers find a mistake.

- `examples-leak-check` and `memory-fuzz` compare the output of a program with that of its reference build. The output has the order in which `drop` methods run.
- This comparison is the most important check. A borrow that ends too late can read memory that is valid but has another value. Then `--check-leaks` and `--asan` report nothing.
- Two differences are allowed. A `dyn` value can hide a type with a `drop` method. Its names can borrow or share it, so `drop` can run earlier or later. The random programs mark these lines with `~`, and the gate compares them without their order. The other one is the capacity of a vector: `vec.take_at` and `vec.pop` give room back only when the vector has one owner. A program that prints a capacity is in `SHOWS_COUNTS` in `scripts/ci/leak-gate.py`.
- **Normal builds.** With `--check-leaks` and `--asan` the runtime does each count, read, write and `push`, so that it can check them. In a normal build, generated code does most of them itself. So `memory-fuzz` also builds the first ten cases of some programs without these options, once with `--release` and once with `--system-allocator`, and compares the output: of every second program in `make ci` and of one of 20 at night (`--normal-every`). With `--release`, clang needs about a second for each case, so all cases of a program would bring this build near the limit of 120 seconds on a slow machine. With `--system-allocator` the system overwrites released memory (`MallocScribble`, `MALLOC_PERTURB_`). A compiler that writes elements without a look at the other owners passes the other builds and fails here.
- `Ownership::count_every_copy` (`src/ownership.rs`) is the switch. When you add a result of the analysis that saves a count, turn it off for this build too.

## Random programs

`scripts/ci/memory_programs.py` writes the programs, and `scripts/ci/memory-fuzz.py` runs them. One case depends only on its seed. It has one or two helper functions and a main function with strings, vectors, structs, enums, `Option`, tuples, closures, `dyn` values, types with a `drop` method and maps. It moves, shares, borrows, changes and captures them in branches, loops, `match` with guards, `?` and early exits. One more function (`Lender`) has reference parameters, lends variables and their parts with `&` and `&mut`, and changes them behind the references. It lends elements of vectors too, and calls methods that change them in their place. In every second case it does so with values in boxes that share their content (`Boxer`). A change of an element that reaches another owner of the vector can be the same in all builds, so the programs compare the other owner before and after the change, and stop when it differs. It has random numbers of its own, so the other functions of a seed do not depend on it. So has the function of `Writer`: it changes elements of local lists in loops, and between the writes it makes new owners in each way that a program has, also with `break`, `continue`, `?`, closures and lists in lists. The function of `Looker` reads values of a map, and changes the map while a name, an operand, a guard or a closure still needs them. Most cases have more than one way to the map and change it through each of them: a second name of an element, a name on one path only, an `Arc` or a `ThreadLocal`. The function of `Nester` has a map whose values are maps, and changes both levels. The generator follows what each map has in it, so the program compares each number with the right one: a map that ended too early has no entries. It also changes vectors of maps while a call or a second name of the vector still has them, and compares each map with what it was before. Many cases go into one program, because the compile time of one program is mostly that of `std` and the runtime.

A failure prints its seeds and the command that repeats the program at once, and with `--output` it saves the whole program. So they are there too when a job reaches its time limit. After the last program, the gate looks for the case that fails, and prints a reduced program:

```text
memory-fuzz: FAILED output: --check-leaks prints '<null>' instead of 'c0/1/lit5'
seed 3085; repeat it with:
    python3 scripts/ci/memory-fuzz.py --first-seed 3085 --count 1
reduced program (output):
...
```

1. Run the printed command. Add `--reduce-seconds 600` for a smaller program.
2. Save the reduced program and run it with `liyana run FILE --check-leaks`, once with and once without `--count-every-copy`.
3. If it is right with `--count-every-copy` and wrong without, the mistake is in the analysis or in the code that uses it: `src/ownership/data.rs`, `src/last_use.rs` or `src/codegen/generator_borrow.rs`. If it is wrong in both builds, look into `src/codegen/generator_memory.rs` and the runtime.
4. Add the reduced program as a test to `tests/memory_management_tests.rs`.

**Programs that panic.** With `--panics calls`, a helper function that most expressions use panics for one of 13 texts. With `--panics drops`, a `drop` method panics once in each case. Each case runs in a task, where the panic ends. The case then has to release everything exactly once, in the same order in all builds. A mistake here is often in the lines that say what a function owns, see "Panics and Unwinding" in [AI agent implementation](../maintainer/ai-agent-implementation.md).

Clang itself stops at a few very large functions with `--asan` ("error in backend: Incomplete scavenging after 2nd pass", about 3 of 10,000 cases). The gate builds such a program again with `-O1` and says how many there were.

**Programs in parts.** The compiler divides [a large program](../llvm-backend.md#large-programs-in-parts), so that the next build after a small change is fast. A program with 25 cases gets many parts, and needs about 50% more processor time with them. So the nightly run has parts in one of five programs (`--parts-every 5`) and builds the others as one, with `LIYANA_BUILD_PARTS=1`. The printed command has this variable too. All other checks are the same for both. Almost all the time goes to `liyana` and `clang`; the programs themselves need less than a tenth of a second.

**Cases in one program.** The time of a build grows with the number of its cases: 12, 25, 50 and 100 cases all need about 0.6 s of processor time for each case and build. So a large program saves nothing, and only brings each build nearer to the limit of 120 seconds. The nightly run has 25 cases in a program (`--batch 25`), as `make ci` has. With 100 cases, a build needed 70 to 90 seconds on a fast machine of GitHub and more than 120 on a slow one, and up to 96 of 100 programs of a part had no result. The machines of one night differ by a factor of up to 1.9. The result of each run has a line such as `memory-fuzz: the slowest of 1260 builds (--release) needed 31% of its time limit`. Most often it is a normal build with `--release`, which has only ten cases (`NORMAL_CASES`). When the line says more than 50%, find out what became slower, and take fewer cases for one program. Do not wait for the first failure.

Useful options: `--first-seed`, `--count`, `--batch` (cases in one program), `--minutes`, `--output DIR` (save failing programs), `--liyana PATH` (another compiler, for example an older one with `LIYANA_STD_ROOT` set to its `std`).

**When the language gets a new form** that moves, shares or borrows a value, add it to `Generator` in `memory_programs.py`. Such a change gives every seed another program, so check the errors in the table below again and choose another `FIRST_SEED` when one is no longer found.

**What the gate can prove.** These errors were put into the compiler on purpose, one at a time. The table says how many of four programs with 50 cases each (`--batch 50`, the seeds of `make memory-fuzz`) failed then:

| Error | Failed programs |
|---|---|
| A `match` reads the parts of its value from the place that a guard has changed | 3 |
| A value on the stack keeps the borrow of an earlier value with the same register | 1 |
| A name still borrows after its source changed, in both analysis passes | 3 |
| A loop looks only once at what its next turn reads | 4 |
| A name still borrows after its source changed through a `RefMut`, in both analysis passes | 1 |
| A name still borrows from a box after another part of the box changed, in both analysis passes | 4 |
| A call gives a variable to its parameter while a reference or a closure in the same call looks into it | 4 |
| The address of an element for a change does not make its vector unique | 4 |
| The address of an element in an argument is computed before the other arguments | 4 |
| A name still borrows from a vector after the program made a reference that can change an element, in both analysis passes | 0; `tests/reference_tests.rs` finds it (`elements_keep_their_values_while_their_vector_changes`) |
| A local list keeps its mark for one owner when `aic_mem_retain` adds another one (`src/codegen/owner_marks.rs`) | 4 |
| The same for a call of a function of the program | 3 |
| A local list keeps its mark for pushes, whatever happens between two pushes (`%room` in `src/codegen/owner_marks.rs`) | 0, with 10 cases in each program; `tests/memory_management_tests.rs` finds it (`a_loop_that_pushes_writes_the_same_as_one_that_always_asks`) |
| A name still borrows after its source changed, only in `src/ownership/data.rs` | 0, and no program is wrong: `src/last_use.rs` checks each borrow again |
| A name still borrows from a map after the map changed (`src/ownership/data/map_reads.rs`) | 4 |
| An operand or a guard still borrows from a map after the map changed | 4 |
| A second read of a map ends what the analysis knows about an earlier name for a value of it | 0; `tests/map_read_tests.rs` finds it, and the seeds 0 to 199 do |

A mistake that needs a rare combination can pass the 200 cases. The first long run, with 26,500 cases, found nine programs with a wrong borrow and one for which the compiler never ended. All other tests had passed.

## Soak test

`scripts/ci/memory-soak.py` starts `benchmarks/memory/soak_server.liy` and sends it requests from four clients. The server decodes orders from JSON, keeps two maps behind a mutex and a read-write lock, and starts one to four tasks for each report, which send their results through a channel. Four worker threads get the connections through a channel. A client uses each connection for 50 requests, and for 100 in the run with 1,000,000 requests, because macOS has only 16,384 ports for clients. The requests look like HTTP, and the server has a small reader for them on `std.net`. It reads only what the script sends.

- **Every answer is checked,** and at the end the server says how many requests each route had. One of eight requests must be refused: broken JSON, a missing field, an order for nothing, an unknown customer, an unknown path. One of ten connections closes in the middle of a request.
- **Memory of the normal build.** The script reads the memory of the process after each tenth of the requests, while no request is on its way. When the last value is more than 5% above the first one, the same server gets the same number of requests again. The gate fails when its memory grows by more than 5% of the first value in this second round too. A leak does, because it grows with the requests. On a busy Mac, the memory of a server without a leak can make one step of about 110 KiB (6 to 7%) and stay there: this was seen three times.
- **Open objects.** The same requests go to a build with `--check-leaks`. The server ends after `POST /stop`, and the runtime reports every block and handle that is left.
- **Handlers that panic.** One of 16 requests is a division by zero in a function that holds both locks and a channel with a message. The client must get status 500 and the end of its connection. All later answers must be right, so the locks are free and have their old values. The script counts the messages of the panics too.

**The allocator of the system.** The script sets `MallocSpaceEfficient=1` (macOS) and `MALLOC_ARENA_MAX=1` (Linux) for the server. Without it the server grows on macOS from 2,560 to 2,880 KiB in 1,000,000 requests, and to 3,296 KiB in 4,000,000. That is not a leak: `heap` shows 496 live blocks after 200,000 requests and 497 after 4,000,000. The allocator keeps free pages for each processor, and the threads of the server meet on more of them with time. With the setting, the memory stays at 1,600 KiB. So a server in production can be some hundred KiB larger than its live blocks.

Small blocks are not in this: they come from [the pages of the runtime](../maintainer/implementation/runtime.md#heap-memory-mem-t2-470).

**When it fails,** find out which request does it: leave only one kind in `KINDS`. `LIYANA_LEAK_TRACE=1` lists the blocks that are left. When only the normal build grows, compare `heap PID` (macOS) after few and after many requests.

**What the gate can prove.** These errors were put into the server on purpose, and `make memory-soak` had to find them:

| Error | Result |
|---|---|
| Each order adds one `Int` to a vector that is never emptied (4 bytes for each request on average) | +22% in the normal build |
| The request that stops the server makes one lock that contains itself | `open_handle_detected` with one `Mutex` |
| The server does not remove the mark of a lock after a panic | status 503 for the next order |
| One of 40 requests adds one `Int` to such a vector (0.2 bytes for each request) | not found with 100,000 requests: +4.2% |

## Speed gate

`scripts/ci/memory-speed.py` builds the programs in `benchmarks/memory/speed/` with `--release` and compares their instructions and cycles with `benchmarks/memory/speed.json`. More than 20% above the baseline is a failure. Each run of a program must also print the text in `outputs` of that file: a program that does something else has no useful count. `make memory-speed` first runs `scripts/ci/memory_speed_tests.py` and `scripts/ci/program_speed_tests.py`, the tests of the gate itself and of the [speed test of whole programs](program-speed.md), which works in the same way.

The last line always has one of four results and the reason:

| Result | Meaning | Exit code | Exit code with `LIYANA_REQUIRE_SPEED_VERDICT=1` |
|---|---|---|---|
| `PASSED` | right outputs, and no loss above 20% | 0 | 0 |
| `FAILED` | a loss, a wrong output, a program that does not compile or run, a broken baseline, or a number that this machine should have is missing | 1 | 1 |
| `SKIPPED` | nothing to compare with: another system, or no baseline for this machine | 0 | 1 |
| `UNMEASURED` | no `valgrind` on Linux, or a virtual machine with macOS that does not count | 0 | 1 |

`ci.yml`, `nightly-fuzz.yml` (on Linux) and `release.yml` set `LIYANA_REQUIRE_SPEED_VERDICT=1`. On the machine of a developer the gate only informs when it cannot judge.

`target/e8/memory-speed.json` has the same result and reason, the machine, the versions of clang and valgrind, the commit and whether files were changed, the address of the run on GitHub, and the numbers. The numbers are there only when all programs printed what they should.

| Program | Step | What it repeats | Allowed by the step, in million cycles | Now |
|---|---|---|---|---|
| `pass_string` | 3.8 | a call of a function that only reads a string | 175 (1.5 times the time before MEM-T2) | 98 |
| `for_in` | 3.9 | `for item in items` that only reads | 1,280 (1.25 times the time before MEM-T2) | 128 |
| `push` | 3.2 | `vec.push` on a vector with one owner | 369 (the time before 3.1) | 41 |
| `change_element` | 3.2 | `items[i] = items[i] + 1` | 373 (the time after 3.1) | 19 |
| `structs` | 3.2 | a struct with a string and a vector is made, passed and released | 237 (the time before 3.1) | 206 |
| `read_fields` | 3.9 | names for fields, and a loop in a loop | no number in the plan; 3,230 before 3.8 and 3.9 | 97 |
| `closure` | 3.9 | a closure that captures a string and is called | no number in the plan; 856 before 3.8 and 3.9 | 27 |

The steps gave their limits in seconds on one day. The compiler of that day (`3bae8c6`, after 3.7) still exists, so its cycles give the same limits in cycles.

**Why no time.** On the same Mac the same programs took 1.55 times as long later, when it was in low power mode. The time of a program divided by the time of a program in C still changed by 12 to 30% between two measurements. Instructions change by less than 0.5%, also with other work on the machine. The best number of cycles of 12 runs changes by 1 to 9%.

**Load does not make it fail.** Other programs can only add cycles, so the best run counts, and a program that needs too many cycles gets up to 80 runs before the gate says so. The gate stops after 12 runs when all programs are fast enough, which takes about 30 seconds with the builds.

| Loss, made by doing more of the same work | Runs of the gate | Load average (14 cores) | Reported |
|---|---|---|---|
| none | 11 | 24 to 91 | never |
| 10% | 10 | 29 to 90 | never |
| 25% | 3 | 23 to 33 | each time, for all seven programs |

Two real losses were tried as well. With the compiler of 3.7, four programs fail, for example `pass_string` with 48% more instructions and 31% more cycles. With a runtime that reads each count with an atomic addition, `change_element` has 1.4% more instructions and 26% more cycles, and fails too.

**The baseline** belongs to one processor and one version of clang. Applications can set the variable `MallocNanoZone=0` for all that they start, and a program that allocates then needs up to a quarter more instructions on macOS. The gate runs its programs without this variable, so the numbers are the same in each terminal. `python3 scripts/ci/memory-speed.py --record` measures it again with 80 runs of each program, and refuses to write a program that misses its limit. Do that when a new clang changes the numbers, or when a slower program is intended; then say why in the commit. On another processor the result is `SKIPPED`.

**Linux.** Linux needs `perf` to count, and most virtual machines do not count at all, also those of GitHub. So the gate uses Cachegrind (`apt-get install valgrind`), which runs each program once and counts its instructions. The number hardly depends on the machine, so all Linux machines with one kind of processor share a baseline: `Linux x86_64` or `Linux aarch64`. It depends on clang and the C library. Cachegrind counts no cycles, so on Linux the gate does not find a step that only takes longer, such as an atomic one.

**The baseline of `Linux x86_64`** has the middle counts of five runs on GitHub from 2026-12-26, with four commits. They are less than 0.001% apart. These runs did not compare the outputs yet, but the gate does so each time before it uses the baseline. There is none for `Linux aarch64`.

**A new baseline for Linux** comes only from GitHub, because all Linux machines of a kind share it. `--record` refuses to write one. The jobs `memory-linux` (`ci.yml`) and `sanitizers` (`nightly-fuzz.yml`) upload their report as `memory-speed-linux` and `memory-speed-ubuntu-latest`. Take the reports of three runs of one commit:

```bash
gh run download RUN_ID --repo keaz/aicore --name memory-speed-linux --dir speed/1
python3 scripts/ci/memory-speed.py --accept speed/*/memory-speed.json
```

`--accept` shows how far the counts of the runs are apart, and writes the middle one and the addresses of the runs into `benchmarks/memory/speed.json`. It refuses reports that are not from GitHub, have changed files or no numbers, are from different versions of clang, or differ by more than 2%. It also refuses reports of two commits, unless both have the same `src/`, `std/`, `Cargo.lock`, `Cargo.toml`, `speed_gate.py` and programs. Then review the difference, say in the commit why the numbers change, and commit it. A run that failed only because of a loss has its numbers too, so an intended loss can become the new baseline.

## Counts gate

`make memory-counts` builds 13 programs with [`--count-memory`](../reference/memory-counts.md) and compares what they do with the reviewed counts in `benchmarks/memory/counts.json`. It takes about 15 seconds. The speed gate says that a program takes longer. This gate says which operations it does more often, and where, also when the loss is too small for the speed gate.

The programs are the seven of the speed gate and these in `benchmarks/memory/counts/`:

| Program | What it does |
|---|---|
| `callbacks` | functions as values: callbacks of `std.vec`, closures in structs, a closure in a loop |
| `json` | text to JSON to nested structs and back |
| `map` | a map with texts as keys that grows, changes and loses keys |
| `shared_vector` | nested vectors with two owners in nested loops |
| `tasks` | closures, channels and an `Arc` that go to other threads |
| `text` | texts that grow in a loop, and texts that are taken apart and joined |

### Verdicts

| Verdict | Meaning |
|---|---|
| same | Every count is the same. The places can be others; then the gate says so. |
| better | At least one count fell, and none rose. |
| worse | At least one count rose, also when others fell. |
| not measured | There is no verdict, and the gate says why: the program does not build, fails or prints something else, its report is not complete, it has no reviewed counts, it changed after the review, or it is gone. |

Below the verdict are the counts that changed, and the places in the source with their old and new counts, the largest change first. A place is a file, a function and the code, not a line number, so a new line above it changes nothing. `target/e8/memory-counts.json` has all of it.

The last line is the result of the run:

- `PASSED`: each program has a verdict, and no count rose above the limits.
- `FAILED`: a count rose above the limits.
- `UNMEASURED`: a program has no verdict.
- `SKIPPED`: the system is not Linux or macOS.

### When it stops a build

All results but `PASSED` are warnings at first. With `LIYANA_REQUIRE_MEMORY_COUNTS=1` they are errors. An [exception](#exceptions) accepts a higher count for some time. To turn that on in CI, set the variable at the step `Memory counts` of `memory-linux`. [The record](memory-gate-record.md) has the runs so far. Without the variable the gate still ends with an error when `counts.json` is missing or broken, and when the gate itself stops.

A count is above the limits when it rose by **more than 1% and by at least 10 operations, or 1000 bytes**. For a count that was 0 only the second part counts.

The limits are not there for noise, because the counts have none:

| Compared | Runs on macOS | Runs on Linux | Different reports |
|---|---|---|---|
| each of the 13 programs, half without the optimizer and half with `--release` | 20 of each | 20 of each | none |
| `tasks`, which has threads, several at the same time | 600 | 300 | none |
| `json`, several at the same time | 200 | 0 | none |

They leave room for a change that is right and costs a program a few operations at its start. What happens again and again in a program is far above them.

`free`, `release.last` and `check_unique.unique` are not compared, because they follow from the other counts.

### One file for all systems

`counts.json` has no part for a system, a processor or a version of clang, because the compared counts do not depend on them:

- The compiler decides about each copy and each reference before it knows the target. Clang cannot take an operation away, because the runtime counts it with an atomic addition.
- The bytes of a block are the size of the elements. All supported targets with counts have pointers of 8 bytes and align each type in the same way. The only exception are `Int128` and `UInt128` on x86-64 with a clang before version 18, which aligns them to 8 bytes instead of 16. So the programs of this gate have no 128-bit integers.
- The bytes of `bookkeeping` do depend on the system and the environment: the runtime keeps structs of the C library there, and a copy of the variable `LIYANA_SANDBOX_PROFILE`. They are not compared, only the number of these blocks.

The table shows where the counts of all 13 programs were the same:

| System | Processor | clang |
|---|---|---|
| macOS | arm64 | Homebrew 23.1.7 and 22, Apple 21.0.0 |
| macOS with Rosetta | x86-64 | the same three |
| Ubuntu 24.04 | arm64 | 18.1.3 |

Linux on x86-64 comes with the first run of `memory-linux` on GitHub.

When the same commit gives other counts on one system only, do not update the file from there: the gate would then fail on the others. Find the reason first. `machine` and `tools` in `target/e8/memory-counts.json` say where a report is from, and the places say which code does it. A program that depends on the system has to change. If the runtime has to do other work on one system, leave that count out in `COMPARED` of `memory-counts.py`, with the reason, as for the bytes of `bookkeeping`.

### When the counts change

1. Look at the places. A place in `std/` or in a program that you did not change means that the compiler or the runtime does more there.
2. `liyana run --count-memory benchmarks/memory/counts/NAME.liy` has the counts of all places of one program.
3. When the new counts are right, or better, run `make memory-counts-update`. It prints each difference and writes `counts.json`, which has a line for each place. Commit the file together with the change, and give the reason for each count that rose in the message of the commit.

`make memory-counts-update` writes nothing when one program has no counts, or prints something else than before. Then a program is wrong, and its counts say nothing. If the new output is right, change `output` in `counts.json` by hand first.

A new program needs a `.liy` file in `benchmarks/memory/counts/` and an update. It has to do the same work in each run: no time, no random numbers, and no thread that is still running at the end. A change of a program needs an update too.

**Going back.** `counts.json` belongs to the source of one commit, and nothing is kept outside of the repository. When a change is reverted, its counts are reverted with it.

### Who accepts higher counts

A change that needs more operations and updates `counts.json` in the same commit passes, because it agrees with itself. So CI also compares with the commit before it: the target of a pull request, or the last commit before a push. It takes the programs and the reviewed counts of that commit, and runs those programs with the new compiler and `std`. A count above the limits gives a warning, and the table on the page of the run shows it. The reviewer decides. On a developer machine, `make memory-counts AGAINST=main` does the same for the commit where the branch left `main`.

CI never writes `counts.json`: `--update` refuses to run there. The job has no secrets, so it also runs for pull requests from forks.

## Ownership gate

`make ownership-check` makes the [ownership report](../agent-tooling/ownership-report.md) of the 13 programs of the counts gate, and compares it with the reviewed ones in `benchmarks/memory/ownership/`. The comparison is [`liyana diff --ownership`](../agent-tooling/commands/liyana-diff.md#compare-two-ownership-reports). It runs no program, so it needs two seconds and gives the same result on each machine.

The two gates answer different questions. The counts gate says what a program really did with one input. This gate says what each function can do, also on a path that the program does not take. So it finds a loss in a function before a program pays for it, and it names the value and the later read that cause a second owner.

### Verdicts

| Verdict | Meaning |
|---|---|
| same | No function has a difference. Its lines can be others. |
| changed | Functions are new or gone, and no other one costs more or less. |
| better | A function does less, and none does more. |
| review | `liyana diff` cannot say it, for example because a function has another name and other costs. |
| worse | A function can do something that it did not do before, or does it at one more place. |
| not compared | There is no verdict, and the gate says why: the program does not compile, it has no reviewed report, it is gone, or the two reports do not fit, such as `model_differs` for another version of the cost model. |

A function that got worse makes its callers worse. The gate has one line for all of them, at the function whose code changed. `target/e8/ownership.json` has each function with all its changes, and the commands that show the same comparison.

### When it stops a build

Two kinds of findings can stop a build. All others only warn.

| Finding | `kind` in `liyana diff --ownership` |
|---|---|
| A value gets a second owner in a loop, and did not before. The next change of the value then copies it. | `share_added` with `new.in_loop` |
| An operation was absent, and nobody knows now. Or there is one more reason for unknown answers. | `answer_lost`, `reason_added` |

The last line is the result: `PASSED`, `FAILED` (there is such a finding), `UNMEASURED` (a program has no verdict) or `SKIPPED` (not Linux or macOS). All results but `PASSED` are warnings. With `LIYANA_REQUIRE_OWNERSHIP=1` they are errors. An [exception](#exceptions) accepts a finding for some time. Without the variable the gate still ends with an error when there are no reviewed reports, and when the gate itself stops.

**When to turn it on.** Set `LIYANA_REQUIRE_OWNERSHIP=1` at the step `Ownership` of `memory-linux` after 14 days in a row without a false finding in the runs for `main`. A finding is false when the function costs no more than before. When there is one, fix the gate or the compiler, add a test, and count the 14 days again. A finding that is right, but that the reviewer accepts, is not false. [The record](memory-gate-record.md) has the runs so far.

### Compared with an older commit

A change can make a program worse and update its report in the same commit. So CI also compares with the commit before it, as the [counts gate](#who-accepts-higher-counts) does. On a developer machine, `make ownership-check AGAINST=main` does the same for the commit where the branch left `main`. This makes two more comparisons:

- **The modules of `std` in both versions, both read by this compiler.** So each difference comes from the change of `std`, and it is found in the function where it starts, also when no program calls it. These reports are not in the repository. A finding that can stop a build counts here too.
- **The programs and the reviewed reports of the older commit, with this compiler and this `std`.** A loss gives a warning, and the reviewer decides. The gate names the cause: the compiler, `std`, or both. To find it, it reads the program once more with this compiler and the older `std`. A change of a program itself is not part of this comparison. The reviewer sees it in the change, next to its new report.

### When a report changes

1. Look at the functions that the gate names. `liyana check FILE --report-ownership --function NAME` says all about one function.
2. When the new report is right, or better, run `make ownership-update`. It prints each difference and writes the reports that have one. Reports in which only lines moved stay as they are.
3. Commit the reports together with the change, and give the reason for each loss in the message of the commit.

`make ownership-update` writes nothing when a program does not compile, and it refuses to run in CI. The reports belong to the source of one commit, and nothing is kept outside of the repository: there is no cache with a key that can be wrong. When a change is reverted, its reports are reverted with it.

After a change of `model_version`, or of the first number in `schema_version`, all programs are `not compared`. Then review the change of the cost model or of the form, and write all reports again.

**Going back.** To turn the gate off, remove the variable, and it only warns again. Nothing else depends on it.

**In a package of your own** the same comparison needs three commands: see [compare two reports](../agent-tooling/ownership-report.md#compare-two-reports). With `--fail-on-regression`, `liyana diff` ends with 1 when a function is worse.

## A build after a change

`make cached-builds` also changes one number in `compiler/liyanac/tools/liyanac/src/main.liy` and builds the new compiler again. It prints the time and compares it with a limit: 30 seconds for a debug build and 60 seconds for a release build. Nothing else of the gate runs beside this build.

What the build does again:

| Step | Debug | Release |
|---|---|---|
| Check the program and write its LLVM text | all | all |
| Optimize | nothing | the whole program, because LLVM puts functions of one part into another ([reason](../llvm-backend.md#large-programs-in-parts)) |
| Machine code | 1 of 8 parts | 2 of 8 parts |
| The C runtime | nothing | nothing |

The second part of the release build is there because the changed function is inlined into a closure. The name of a closure is a checksum of its content, so it gets another name and goes to another part. Both parts are compiled at the same time, so this costs processor time and almost no time on the clock.

So the time of a release build after a change grows with the program, and the cache cannot help. These times are from a quiet Mac with 14 processors:

| `liyanac` | LLVM text | Debug | Release | of it, the optimizer |
|---|---:|---:|---:|---:|
| `9c102b2b`, before the parser | 2.7 MB | 0.9 s | 2.3 s | 1.5 s |
| `b535eb92`, with the parser | 13.2 MB | 4.2 s | 11.2 s | 5.6 s |

**Why 30 and 60.** The debug build is for the daily work on the compiler, so its limit stays strict. The release build needed 39 seconds on GitHub with the parser, while three other programs were built on the same four processors. Alone it needs less: on the Mac 11 seconds, and 18 seconds beside seven others. 60 seconds is one and a half times the 39 seconds, because the machines of GitHub are not equally fast.

**When to look at the limits again.** At the gate of each phase of [the port](../selfhost/port-plan.md#numbers-of-the-gates), and earlier when the release build needs more than 45 seconds on GitHub or the debug build more than 20. Look first at what the build does again. A limit goes up only when that is the table above, and with new numbers here.

## Exceptions

An update accepts a loss for good. An exception accepts it until a day, and the reviewed file stays the good one. Use it when a later change removes the loss again, or for a loss in `std` that is right: there is no reviewed file for `std` that an update could change.

The counts gate and the ownership gate read `benchmarks/memory/exceptions.json`. The file does not exist as long as there is no exception:

```json
[
  {
    "program": "benchmarks/memory/counts/json.liy",
    "function": "order",
    "kind": "share_added",
    "owner": "the-login-of-a-person",
    "reason": "#568 moves the value",
    "until": "2027-01-31"
  }
]
```

| Field | Ownership gate | Counts gate |
|---|---|---|
| `program` | the path of the program, or `std` | the path of the program |
| `function` | the key that the gate shows, such as `order` or `std.vec::count`. It also counts for its callers, which are worse because of it. | the function of the place, as the gate shows it |
| `kind` | `share_added`, `answer_lost` or `reason_added` | a count such as `copy.count` |
| `owner`, `reason`, `until` | who takes care of it, why, and the last day | the same |

- The gate still shows the loss, with the owner, the reason and the day.
- In the counts gate the exception accepts only what the count rose in this function. The rest of the program is judged as before.
- After its last day an exception accepts nothing, and the gate says that it ended. So a run can fail without a change of the code. That is only a warning in `make ci`. It is an error where the variable of the gate asks for a complete result.
- An exception that fits nothing gives a warning. Remove it then.
- A file with a missing field, an unknown `kind` or a wrong day is always an error.
- With `AGAINST=REF`, an exception that the older commit does not have gives a warning, and it does not count when the gate compares with the reviewed file of that commit. The reviewer sees both, the loss and the new exception.

## One table for all four gates

`make cost-summary` prints the results of `make ownership-check`, `make memory-counts`, `make memory-speed` and `make program-speed` in one table. It reads their reports in `target/e8/` and measures nothing. A report from another commit is no result. In CI the table is on the page of the run of `memory-linux`, and of the nightly run that measures whole programs. The commands in it give the same results on a developer machine.

## Test with AI agents

`scripts/ci/agent-tasks.py` gives 29 small tasks to an AI agent, with the guide for agents and the compiler as its only help, and records for each task whether the result is right and how many versions of the program did not compile. It runs by hand, because it needs a model. With `--min-correct` and `--min-first-pass` it fails when the score is too low, and `results.json` says which tasks, compiler and model a run had. The [README of the tasks](../../benchmarks/agent-tasks/README.md) says how. `make agent-tasks-check`, part of `make ci`, tests only the tasks and the script, without a model and without a network: it takes about one minute.

`scripts/ci/agent-pairs.py` compares two languages: an agent makes the same change in the same project in Liyana and in Rust. `make agent-pairs-check`, also part of `make ci`, tests one of the six pairs of projects (`AGENT_PAIR`), the judge and the report without an agent. `make agent-pairs-check-nightly` tests all six pairs and complete runs with recorded steps, in about one minute. Run it after a change to a pair or to the scripts. The [README of the pairs](../../benchmarks/agent-tasks/pairs/README.md) says how to run and how to read a comparison.

## Sanitizers

Clang instruments a function only when it has the attribute `sanitize_address` or `sanitize_thread`. `add_function_attribute` (`src/codegen/mod.rs`) adds it to every function that the compiler generates. Without it only the C runtime is checked.

- The gates print the first report of each failed program as a whole, at most 150 lines of it. To see it again, run the program alone: `liyana run FILE --asan` or `liyana run FILE --tsan`.
- ThreadSanitizer for Linux also reports a race between the use of a descriptor and its `close`. The one for macOS does not follow descriptors, so such a race shows up on Linux only.
- ThreadSanitizer sees the `memcpy` and `memcmp` calls of a library that is built without it, but not its atomic steps. OpenSSL 3.5 and later read the table of their algorithm names without a lock, which is safe, and ThreadSanitizer reported a race there. So a build with `--tsan` fills this table before a second thread can use OpenSSL (`aic_rt_tls_fill_names` in `src/codegen/runtime/part04.c`). No report is hidden, so a race on a connection that two threads use still shows up.
- On Linux, `FATAL: ThreadSanitizer: unexpected memory mapping` means that the system uses more random address bits than clang supports: `sudo sysctl vm.mmap_rnd_bits=28`.

## Cost

`make ci` takes about two minutes longer with these gates on a Mac with 14 cores. Each gate uses up to 8 processes. With `make -j ci`, or when other programs need the machine, set a smaller number: `LIYANA_GATE_JOBS=4 make ci`. On an overloaded machine the gates and tests with a time limit fail. One random case takes about 1.9 s of processor time for its three builds with a release build of the compiler, and 2.2 to 2.8 s on most machines of GitHub. So 10,000 cases, with the 2,000 that can panic, take about two hours with four jobs there, and about three on a slow machine. `make memory-soak` takes about one minute, half of it for the two builds of the server, and 1,000,000 requests take about four minutes. `make memory-speed` takes about 30 seconds, `make memory-counts` about 15, `make cached-builds` about 35 with three jobs, and `make ownership-check` about 8, most of it for its own tests. The nightly workflow splits the random programs into nine parts.

All gates start each program with a time limit, in a process group of its own, and remove its files. Each gate has a build cache of its own (`LIYANA_BUILD_CACHE`), so it compiles the C runtime once for each set of flags. The key has the flags, so a build with a sanitizer never gets an object from one without it (`tests/build_cache_tests.rs`).
