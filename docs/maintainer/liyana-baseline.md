# The State Before The Rename To Liyana

*For the maintainer.*

The epic [#768](https://github.com/keaz/aicore/issues/768) compares its results with this page. It is for the commit `1775e000` of 2026-12-31, the last one before the rename. The names and rules are in the [compatibility policy](../compatibility-migration-policy.md#the-rename-to-liyana).

`tests/upgrade/baseline.json` has the numbers that a program can count, and the command line contract. This makes it again, with a compiler that was built from the commit:

```bash
python3 scripts/release/rename_baseline.py write --commit 1775e000 --program target/debug/aic
```

After a move of sources, this finds each one that is gone or has both endings:

```bash
python3 scripts/release/rename_baseline.py compare
```

## Inputs

| What | Count |
|---|---|
| `.aic` files | 1,000: `examples` 654, `benchmarks` 137, `tests` 91, `compiler` 83, `std` 33, `tools` 2 |
| Examples with a `main` function | 552 |
| Lines of `scripts/ci/example-results.txt` with a result | 635 |
| Lines of `scripts/ci/example-check-failures.txt` with a program | 130 |
| `aic.toml`, `aic.workspace.toml`, `aic.lock`, `aic.registry.json` | 68, 2, 1, 1 |
| Other source templates | 1: `benchmarks/memory/grid/phases.aic.in` |
| Functions with `#[test]` in Rust | 1,264 in `src/`, 2,935 in `tests/` |
| Entries of the port corpus | 12,064: 10,392 files, 1,652 packages, 20 workspaces |

A gate that finds fewer inputs than this after the rename needs an explanation.

## Command line contract

Version 1.0 with 42 commands, the protocol `aic-compiler-json` in the versions 1.0, 1.1 and 1.2, and the exit codes 0 to 3. The compiler of v0.1.0 has 40 of these commands: `cache` and `review` are newer. Nothing of v0.1.0 is missing. `tests/upgrade_tests.rs` fails when a command, a flag, a form of output or an exit code of the baseline goes away.

## The workspace for upgrade tests

`tests/upgrade/workspace-0.1` has three packages and an `aic.lock`:

| Package | Main file | What it is for |
|---|---|---|
| `app` | none in the manifest, so `src/main.aic` | A module `app.math` in `src/app/math.aic`, a dependency, and a test |
| `cli` | `src/start.aic` | A main file with another name |
| `shapes` | `src/shapes/area.aic` | A library with two modules |

The compiler of v0.1.0 (built from its tag) and the one of `1775e000` give the same results: `lock`, `check`, `check --offline` and `build` pass, `run` prints `39` for `app` and `16` for `cli`, one test passes, and `aic.lock` is the same to the byte. The files of this folder keep their old names after the rename.

## The last release

The last release is v0.1.0 (2026-12-27).

| Check | Result on macOS with Apple silicon |
|---|---|
| `make last-release-check` | Passes: 460 programs, of which 379 build, 71 pass `aic check`, and 10 fail as `scripts/release/expected-breaks.txt` says |
| `python3 scripts/release/last_release.py packages` | Fails: `config`, see below. The other 6 pass |

## Packages

The newest version of each package is v0.1.0.

| Package | Commit | With the compiler of `1775e000` |
|---|---|---|
| `args` | `5622bc3d` | Passes |
| `config` | `00d6b682` | Fails |
| `http` | `76be18cf` | Fails |
| `log` | `c1f18a2f` | Passes |
| `pool` | `66616430` | Passes |
| `retry` | `dff92a4f` | Passes |
| `routing` | `9c41d359` | Passes |

`aicore-web` (tag `aicore-web-v0.1.0`, `32475f3a`) and `aicore-postgres-client` (no tag, `9e5c886a`) have no check in this repository. Their state is a part of [#784](https://github.com/keaz/aicore/issues/784).

## Checks on GitHub

- [CI](https://github.com/keaz/aicore/actions/runs/52963198924) and [Security](https://github.com/keaz/aicore/actions/runs/52963198818) pass for `1775e000`, on Linux and macOS.
- [Packages](https://github.com/keaz/aicore/actions/runs/52942944254) and [Nightly Fuzz](https://github.com/keaz/aicore/actions/runs/52951192139) fail for `6deff331`, the commit of the last night. `1775e000` had no run of these two.

## Failures that were there before

None of these comes from the rename.

| Failure | Reason |
|---|---|
| `config` v0.1.0 fails `aic check` with `E1242` at `src/config.aic:40` | `JsonError.InvalidInput` has a value now, which is a break with a line in `changes/`. The package needs a new version |
| `http` v0.1.0 loses a proof: `http.wire::Wire::request_head`, index number 6 | The compiler does not prove this step any more. Linux and macOS agree |
| `package:config` is not in `scripts/release/expected-breaks.txt` | It goes away with the new version of `config`, or needs the line |
| Nightly Fuzz: programs with no result after 120 s in 4 of 9 parts, and one part that was stopped | Time limits, on Linux and macOS |
