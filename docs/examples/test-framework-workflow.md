# `liyana test` workflow (`#[test]`, `#[should_panic]`, `#[property]`)

Use `liyana test` to run fixture categories plus source-local attribute/property tests.

## Attribute tests

Import `std.testing` for `assert`, `assert_eq`, `assert_ne`, their `_msg`
forms and `fail`:

```liyana
import std.testing;

fn share(total: Int, parts: Int) -> Int {
    total / parts
}

#[test]
fn test_share() -> () {
    assert_eq(share(6, 3), 2);
}

#[test]
#[should_panic]
fn test_division_by_zero() -> () {
    let _ = share(6, 0);
}
```

A failed `std.testing` assertion prints a structured report, and
`liyana test --json` copies its fields into the case's `assertion` object:

```text
Liyana panic at share_test.liy:9:5: assertion failed: assert_eq
  left: 1
  right: 2
```

See `docs/std-api/testing.md`. The tests of a file that does not import
`std.testing` get a plain `assert` / `assert_eq` / `assert_ne` (no values in the
report). No other function has them: `liyana check` and `liyana test` report `E1218`
for a helper that calls `assert` without the import, and `liyana diag apply-fixes`
adds it (`examples/agent/fixable_test_helper.liy`). Both commands report the same
errors for a file, at the same places.

`liyana testgen` writes such tests for a function, a struct or an enum: see
[output modes](../cli-contract.md#liyana-testgen-output-modes) and the project
`examples/verify/generated_tests`.

A file with a `main` can have tests too: `liyana test` puts a `main` of its own in
the place of it, and a test can call the other one as `main()`. `liyana check`
checks the tests, and `liyana build` and `liyana run` leave them out, so a test with
an error does not stop a build. `examples/test/program_with_tests.liy` is such a
program:

```bash
cargo run --quiet --bin liyana -- run examples/test/program_with_tests.liy
cargo run --quiet --bin liyana -- test examples/test/program_with_tests.liy
```

`liyana test` runs each function of a file that has `#[test]`. The function is not
`async` and not in an `impl` block, and has no parameters (`#[property]` is for
those). `#[should_panic]` needs `#[test]` next to it. Line breaks, comments and other attributes between them do not matter.
Anywhere else these attributes, like an unknown one (`#[tset]`), are `E1376`:
`liyana check` refuses the file, and `liyana test` has a failed case
`<file>::<attributes>`.

A test that cannot fail gets a warning: an empty one (`E4019`), or an assertion
such as `assert(true)` or `assert_eq(x, x)` (`E4020`). A test that returns an `Err`
fails. See [Tests that check nothing](../std-api/testing.md#tests-that-check-nothing).

A test may run for 60 seconds. Then `liyana test` stops it, and it fails with
`the test did not end within 60s and was stopped`. `--timeout <SECONDS>` sets
another limit, and `--timeout 0` none. A test that writes more than 64 MiB is
stopped too. `examples/test/endless_loop.liy` shows the first case:

```bash
! cargo run --quiet --bin liyana -- test examples/test/endless_loop.liy --timeout 2
```

`#[allocation_limit(80)]` next to `#[test]` fails the test when it requests more
than 80 bytes of heap memory, and names the places with the most bytes. See
[Memory](../reference/memory.md#allocation_limit). The second example is over its
limit:

```bash
cargo run --quiet --bin liyana -- test examples/test/allocation_limit.liy
! cargo run --quiet --bin liyana -- test examples/test/allocation_limit_exceeded.liy
```

The tests of a file are one program, which `liyana test` compiles one time. Each test
is a process of its own: a test that panics, runs too long or calls `exit` does
not stop the others, and none of them sees a variable that another one has set.
A test with a type error fails alone. `--jobs <N>` limits how many programs
`liyana test` compiles or runs at the same time; without it, that is the number of
cores. `examples/test/one_process_for_each_test.liy` has such tests:

```bash
cargo run --quiet --bin liyana -- test examples/test/one_process_for_each_test.liy --jobs 2
```

Test programs are [debug builds](../llvm-backend.md#optimization-levels-perf-t1). `--release`, or `-O1` to `-O3`,
runs the tests with the code that a release has. The report names the level:

```bash
cargo run --quiet --bin liyana -- test examples/test/edge_values.liy --release
```

The tests with an `#[allocation_limit(N)]` are a second program, which counts.

## Property tests

```liyana
import std.string;
import std.testing;

fn swapped(pair: (Int, Int)) -> (Int, Int) {
    (pair.1, pair.0)
}

#[property(iterations = 32)]
fn prop_two_swaps_change_nothing(a: Int, b: Int) -> () effects { panic } {
    assert(swapped(swapped((a, b))) == (a, b));
}

#[property(iterations = 16)]
fn prop_generators_cover_all(
    i: Int,
    f: Float,
    b: Bool,
    s: String
) -> () effects { panic } {
    let shown = f"{i} {f} {b} {s}";
    assert(string.byte_length(shown) >= string.byte_length(s) + 7);
}
```

A parameter can have every type with the trait `Arbitrary`: also `Vec`, `Option`, tuples, a struct or enum with `#[derive(Arbitrary)]`, and a type such as `type Port = Int where 1 <= self;`, whose values fulfill the condition. The values are mostly small, and some are at the edges of their type, so a sum of two `Int` parameters can overflow. [Property tests](../std-api/testing.md#property-tests) has the rules.

## Mock IO tests

```liyana
import std.io;
import std.vec;
import std.testing;

#[test]
fn test_mock_reader() -> () effects { io, panic } capabilities { io } {
    let reader = mock_reader_from_lines(append(vec_of("hello"), vec_of("world")));
    let _installed = install_mock_reader(reader);

    let first = match read_line() { Ok(v) => v, Err(_) => "" };
    let second = match read_line() { Ok(v) => v, Err(_) => "" };

    assert_eq(first, "hello");
    assert_eq(second, "world");
}
```

## Run all tests

```bash
cargo run --quiet --bin liyana -- test examples/e7/test_framework --json
cargo run --quiet --bin liyana -- test examples/e7/property_framework --seed 123 --json
cargo run --quiet --bin liyana -- test examples/test --seed 123 --json
cargo run --quiet --bin liyana -- test examples/test --filter std_testing --json
cargo run --quiet --bin liyana -- test examples/test --filter derived_generators --seed 123 --json
cargo run --quiet --bin liyana -- test examples/test --filter edge_values --seed 123 --json
cargo run --quiet --bin liyana -- test examples/test --filter condition_values --seed 123 --json
```

## Run filtered subset

```bash
cargo run --quiet --bin liyana -- test examples/e7/test_framework --filter addition --json
cargo run --quiet --bin liyana -- test examples/e7/property_framework --filter reverse --seed 123 --json
cargo run --quiet --bin liyana -- test examples/test --filter mock --seed 123 --json
```

## Replay a failing run

`liyana test --json` now emits a `replay` object when failures occur.

```bash
! cargo run --quiet --bin liyana -- test examples/test/replay_failure.liy --seed 777 --json > /tmp/liyana-replay-report.json
python3 - <<'PY'
import json
report = json.load(open("/tmp/liyana-replay-report.json"))
print(report["replay"]["replay_id"])
PY
```

Re-run with replay metadata:

```bash
REPLAY_ID="$(python3 - <<'PY'
import json
report = json.load(open("/tmp/liyana-replay-report.json"))
print(report["replay"]["replay_id"])
PY
)"
! cargo run --quiet --bin liyana -- test examples/test/replay_failure.liy --replay "$REPLAY_ID" --json
```

## Mock isolation violation example

`examples/test/mock_isolation_violation.liy` intentionally attempts real `net`/`proc` operations in test mode. The run must fail with structured `sandbox_policy_violation` diagnostics.

```bash
! cargo run --quiet --bin liyana -- test examples/test/mock_isolation_violation.liy --json
```

## CI contract

- JSON mode prints a machine-readable report to stdout.
- Each run also writes this report to `.liyana-cache/test/test_results.json` in the project. `--output-dir <DIR>` names another folder, for example one that CI keeps ([all files](../cli-contract.md#files-that-liyana-build-and-liyana-test-write)).
- Property failure details include iteration, seed, counterexample, and shrunk input, for example `iteration=3 seed=.. counterexample={line: Line { name: "kP", count: 7 }} shrunk={line: Line { name: "", count: 5 }} failure=..`.
- Failing runs emit replay metadata (`replay_id`, artifact path, seed/time/mock profile/trace id) and persist an artifact under `replay/` next to the results. The 20 newest stay.
- Test runner sets deterministic defaults for tests (`LIYANA_TEST_SEED`, `LIYANA_TEST_TIME_MS`) and can run with mocked IO isolation (`LIYANA_TEST_NO_REAL_IO`, `LIYANA_TEST_IO_CAPTURE`).
- In mock isolation mode, accidental real `fs`/`net`/`proc` side effects are rejected with structured diagnostics.
- `io.stdin_is_terminal()`, `io.stdout_is_terminal()` and `io.stderr_is_terminal()` are `false` in this mode, also when a person runs `liyana test` in a terminal.
- `fs.scratch_dir()` works in this mode: it gives the test a new, empty directory that goes away at the end ([One directory only](../io-filesystem.md#one-directory-only)).
- CI reference example: `scripts/ci/examples.sh`.
