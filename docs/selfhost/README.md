# The Self-Host Compiler

*For the maintainer of AICore.*

`compiler/aic/` has a compiler for a small part of AICore, written in AICore. It is a **bootstrap demonstrator**: it shows that AICore can build a program of 44,000 lines, and that this program can build itself.

It is not a compiler for user programs. The Rust compiler in `src/` is the only one, and every command of `aic` uses it. The demonstrator is frozen: it does not get new features of the language.

- [The Way To A Self-Hosted Compiler](port-decision.md): the decision, the milestones, and the rules for the frozen compiler (`docs/selfhost/port-decision.md`)
- [The Plan Of The Port](port-plan.md): when each phase of the new compiler starts, its place `compiler/aicc/`, and the numbers of the gates (`docs/selfhost/port-plan.md`)
- [The Result Of S1](s1-result.md): the speed and the memory of the lexer and the parser in AICore, and what the port found (`docs/selfhost/s1-result.md`)
- [The Forms Of The Results Between Two Parts](port-interfaces.md): what the two compilers write for the comparison, with a version for each form (`docs/selfhost/port-interfaces.md`)
- [Runbook](supported-operation-runbook.md) for the maintainers of the gates: `docs/selfhost/supported-operation-runbook.md`

## What It Can And Cannot Do

`aic_selfhost` is the program that this command builds, in the folder of the repository:

```bash
aic build compiler/aic/tools/aic_selfhost -o target/aic_selfhost_candidate --compiler-mode reference
```

| Statement | Command | Output has | Exit code | Checked |
|---|---|---|---|---|
| It accepts its own source. | `aic_selfhost check compiler/aic/tools/aic_selfhost` | `check: ok` | 0 | CI |
| It builds and runs a program that adds two numbers. The result is the exit code. | `aic_selfhost run tests/selfhost/statements/numbers.aic` | | 42 | CI |
| It writes its own form of the program as JSON. This form is not the one of `aic ir`. | `aic_selfhost ir tests/selfhost/statements/numbers.aic --emit json` | `aicore-selfhost-ir-v1` | 0 | CI |
| It cannot build a program that prints a number. | `aic_selfhost run tests/selfhost/statements/print.aic` | `E5101` | 1 | CI |
| It does not know `while`. | `aic_selfhost check tests/selfhost/statements/while.aic` | `E1030` | 1 | CI |
| An addition that does not fit gives a wrong result without a message. | `aic_selfhost run tests/selfhost/statements/overflow.aic` | | 7 | CI |
| The Rust compiler stops the same program. | `aic run tests/selfhost/statements/overflow.aic` | `integer_overflow` | 1 | CI |
| It has the commands `check`, `ir`, `ir-json`, `build` and `run`, and no others. | `aic_selfhost fmt tests/selfhost/statements/numbers.aic` | `E5200` | 1 | CI |
| It reads a file or the folder of one package, but not a workspace. | `aic_selfhost check compiler/aic` | `E5202` | 1 | CI |
| Its backend knows functions of its own source by name. So the proof "it builds itself" says nothing about other programs. | `grep driver_join_path compiler/aic/libs/backend_llvm/src/main.aic` | `callee_name == "driver_join_path"` | 0 | CI |
| It accepts less than one fifth of the core examples that `aic check` accepts. | `python3 scripts/selfhost/check_statements.py --core-examples` | `less than one fifth: yes` | 0 | By hand |
| It builds itself, and the second and the third result are equal. | `make selfhost-bootstrap` | `supported-ready` | 0 | By hand |

A program proves the table. It takes the commands from this page, so a changed statement needs a changed command:

```bash
python3 scripts/selfhost/check_statements.py
```

`make test-selfhost`, and so `make ci`, runs the lines with "CI". The two other lines need minutes. For the last one, CI has a job of its own (`Self-Host Bootstrap`).

For the cases of the manifests in `tests/selfhost/`, `make test-selfhost` also shows that both compilers accept and refuse the same programs, with the same first diagnostic code.

## Packages

| Package | Part |
|---|---|
| `compiler/aic/libs/source` | Files, positions and spans |
| `compiler/aic/libs/diagnostics` | Diagnostics and fixes |
| `compiler/aic/libs/syntax` | Kinds of tokens |
| `compiler/aic/libs/lexer` | Text to tokens |
| `compiler/aic/libs/ast` | Syntax tree |
| `compiler/aic/libs/parser` | Tokens to syntax tree |
| `compiler/aic/libs/frontend` | Modules, imports and names |
| `compiler/aic/libs/semantics` | Generics, traits and `impl` blocks |
| `compiler/aic/libs/typecheck` | Types, effects, contracts, moves and borrows |
| `compiler/aic/libs/ir` | Intermediate form and its JSON |
| `compiler/aic/libs/backend_llvm` | LLVM text |
| `compiler/aic/libs/driver` | The commands |
| `compiler/aic/tools/aic_selfhost` | The program. It calls `clang` and links the C runtime |
| `compiler/aic/tools/aic_parity` | A tool for the parity tests |
| `compiler/aic/tools/source_diagnostics_check` | A program that tests the packages above |

Each package has a part of what the Rust compiler has. The manifests in `tests/selfhost/` are the exact list of what is tested. The compiler libraries stay outside of `std/`.

## Parity Harness

```bash
make test-selfhost
make selfhost-parity
```

`make test-selfhost` tests the scripts of the gates with small test compilers. It also builds the self-host compiler once, proves the statements above, and compares it with the Rust compiler for the cases of the manifests.

`make selfhost-parity` compares a reference compiler command against a candidate compiler command using `tests/selfhost/parity_manifest.json`. By default, both sides use the current Rust compiler command:

```bash
make selfhost-parity
```

To compare another candidate, name it and its manifest:

```bash
SELFHOST_PARITY_MANIFEST=tests/selfhost/aic_selfhost_driver_manifest.json \
SELFHOST_CANDIDATE=target/aic_selfhost_candidate \
make selfhost-parity
```

To build the self-host compiler and compare it with the Rust compiler:

```bash
make selfhost-parity-candidate
```

That target builds `compiler/aic/tools/aic_selfhost` to `target/aic_selfhost_candidate` and runs `tests/selfhost/rust_vs_selfhost_manifest.json` against the Rust reference compiler.

The report is written to `target/selfhost-parity/report.json`.

The manifest of that comparison is tracked with a coverage map in `tests/selfhost/conformance_coverage.json`. See `docs/selfhost/conformance.md` for the required coverage areas, case policy, and update workflow.

The latest staged compiler is also validated against package, package-member, workspace-probe, and core-example command surfaces by `tests/selfhost/stage_matrix_manifest.json`. See `docs/selfhost/stage-matrix.md` for the matrix scope, report format, and add-case workflow.

For `ir-json` actions, the parity harness parses both compiler outputs as JSON and compares canonical JSON fingerprints. This keeps IR parity stable across harmless whitespace or object-key ordering differences while still failing on malformed IR JSON, schema/contract mismatches, or actual semantic output differences. The report records the comparison kind, raw command metadata, canonical JSON fingerprints, and any JSON parse error for both reference and candidate commands.

The manifests for `aic_selfhost` use `selfhost-ir-json` comparison for the self-host IR schema because the two compilers write different forms. They use `artifact-exists` comparison for `build` which compares that both compilers write a program, and not the bytes of the programs.

Negative conformance cases can use `diagnostic-code` comparison to require matching primary diagnostic codes while still recording the full stdout/stderr fingerprints and diffs. Reports include command lines, exit status, artifact paths for build actions, diagnostic code lists, and unified stdout/stderr diffs for mismatches.

For default `build` actions, the parity harness compares artifact presence and fingerprints. Cases can opt into `artifact-exists` while the self-host driver is validating materialization through a different native codegen path.

## Bootstrap Gate

The gate builds the self-host compiler three times and writes a report:

```bash
make selfhost-bootstrap-report
```

This bounded report command builds `stage0` with the Rust reference compiler, attempts to build `stage1` with `stage0`, attempts to build `stage2` with `stage1` when `stage1` exists, runs the expanded Rust-vs-self-host parity manifest with the latest available stage compiler, runs the stage compiler matrix, and writes `target/selfhost-bootstrap/report.json`. Both `make` targets build the reference compiler first, so the time budget of stage0 does not count the build of the Rust code. By default stage0 uses `cargo run --quiet --bin aic --`; set `AIC_SELFHOST_STAGE0` or `AIC` to point at an already-built reference compiler when the host environment runs the bootstrap gate from a prebuilt toolchain.

The report starts with a `host-preflight` step on every host. It records the required toolchain surface before any stage compiler is built: `cargo`, `clang`, `strip`, and, on macOS, `codesign`. On macOS the same step also records Developer Mode state. The self-host materializer ad-hoc signs Mach-O outputs after `clang` links them, so disabled Developer Mode is not an automatic bootstrap failure for AICore-built artifacts. If an externally produced unsigned artifact hangs in `_dyld_start`, enable Terminal as a developer tool with `spctl developer-mode enable-terminal`, approve it in System Settings > Privacy & Security > Developer Tools, restart the terminal/Codex session, and rerun the bootstrap gate.

The report has a mode. The names say how complete the evidence is. They are [not a promise to users](port-decision.md#the-names-supported-and-default):

- `experimental`: stage0, parity, and the stage compiler matrix can be exercised, but stage1/stage2 failures, reproducibility failures, stage matrix regressions, or resource-budget violations are only reported.
- `supported`: stage0, stage1, stage2, parity, the stage compiler matrix, stage1/stage2 reproducibility, and resource budgets must pass. Native artifacts may match exactly, or may match after platform strip normalization when the only recorded difference is non-loadable symbol/debug table data. Linux uses `strip --strip-all`; macOS uses `strip -S -x`.
- `default`: the supported gate must pass, followed by explicit release approval.

No mode makes the self-host compiler a choice for programs. `aic build` refuses the modes `selfhost`, `supported` and `default` for each input outside of `compiler/aic/`. The mode `experimental` is for the examination of the demonstrator, and `aic build` prints a warning with it.

For the source of the self-host compiler, the maintainers use these commands:

- `aic build compiler/aic/tools/aic_selfhost -o target/selfhost-default/aic_selfhost`, without other options, builds the source with the self-host compiler. It checks the evidence first, and stops when something is missing. This is the only build that uses it without a mode.
- `make selfhost-default-build-check` makes this build.
- `AIC_COMPILER_MODE=fallback aic build <input> -o <artifact>` uses the Rust compiler.

The bootstrap report includes a `performance` object with total duration, per-step duration, maximum produced artifact size, reproducibility comparison duration, and the maximum child-process peak RSS observed by the gate. The budgets come from `docs/selfhost/bootstrap-budgets.v1.json`; the report records the manifest path, schema version, platform entry, baseline values, active budgets, and local overrides under `performance.budget_source`.

The gate also writes performance-specific artifacts:

- `target/selfhost-bootstrap/performance-report.json`
- `target/selfhost-bootstrap/performance-trend.json`

The trend report is the review artifact for comparing a run against the Linux/macOS baselines without scraping logs. See `docs/selfhost/performance.md` for metric meanings, current baselines, local override rules, and the budget update process. Set any budget override to `0`, `off`, `none`, or `disabled` only for local investigation; the gate needs `performance.ok` to be `true`, with the values of the repository.

The release-blocking command is:

```bash
make selfhost-bootstrap
```

That command exits nonzero until all criteria of the mode `supported` are met. It must not be bypassed by copying stage artifacts, reusing the Rust compiler for later stages, or treating missing stage1/stage2 artifacts as success.

## Release Provenance

After `make selfhost-bootstrap` succeeds, this command writes down which files the bootstrap made. A release for users does not have these files:

```bash
make selfhost-release-provenance
```

This target writes `target/selfhost-release/provenance.json`, verifies it, and records checksums for the canonical stage2 release artifact, stage0/stage1/stage2 compilers, the bootstrap report, the parity report, the stage-matrix report, and performance reports. Canonical release artifacts are named `aicore-selfhost-compiler-<platform>-<arch>` for Linux and macOS. The provenance format is `aicore-selfhost-release-provenance-v1`.

The provenance gate fails when required reports or artifacts are missing, when checksums no longer match the bootstrap report, when stage1/stage2 reproducibility did not pass, when performance budget overrides were used, or when the host is not Linux or macOS. See `docs/selfhost/release-provenance.md` for schema details and verification commands.

## Rust Reference Retirement

The Rust compiler stays until milestone S5 of the [port](port-decision.md#milestones). The decision record is `docs/selfhost/rust-reference-retirement.md`, and the checked inventory is `docs/selfhost/rust-reference-retirement.v1.json`.

Run the consistency audit with:

```bash
make selfhost-retirement-audit
```

That target writes `target/selfhost-retirement/report.json` and passes while the inventory, docs, rollback commands, rollback validation schema, tracked Rust/Cargo path classification, and every `retirement_decision` entry are internally consistent. It does not approve removal. The stronger approval gate remains blocked until the issue `#419` decision, bake-in evidence, rollback validation evidence, and replacement/retention mapping are complete:

```bash
python3 scripts/selfhost/retirement_audit.py --require-approved
```

Passing bake-in entries must be machine-verifiable: each entry records `make release-preflight`, `make ci`, source commit, bootstrap report checksum, release provenance checksum, and default compiler-source build artifact checksum. Empty or failed entries do not count toward Linux/macOS bake-in. Rollback evidence is also machine-verifiable through `rollback.validation_evidence`, including the restore source, checkout/build/audit commands, and checksums for the build log, retirement audit report, and marker scan report.

Class decisions are machine-verifiable through `rust_path_classes[*].retirement_decision`. Rust reference compiler classes must use `remove-after-replacement`, while retained Rust host/tooling/test classes must name a non-reference role and provide evidence for each required command before approval. For report-producing commands, the audit verifies the expected self-host parity, bootstrap, and stage-matrix report formats instead of accepting arbitrary checksum-bearing files. After removal, a `retired` manifest expects approved removal class paths to be absent from the repository.

Generate review entries with `scripts/selfhost/retirement_evidence.py` after the corresponding commands have run. The helper records checksums for bake-in, rollback, and class decision evidence and can assemble a candidate manifest under `target/selfhost-retirement/`. After a successful local `make release-preflight`, `make selfhost-retirement-bake-in-evidence` generates the current host bake-in entry, candidate manifest, and candidate audit report from the real local outputs. To validate the rollback source, set `AIC_SELFHOST_ROLLBACK_REF` to the approved tag or branch and run `make selfhost-retirement-rollback-evidence`; the target restores the rollback paths in a temporary worktree before recording build, audit, and marker-scan checksums.

Use `--path-base <bundle>` when creating evidence entries and `python3 scripts/selfhost/retirement_audit.py --evidence-root <bundle>` when auditing a candidate manifest whose reports, logs, and compiler artifacts are stored in a separate release evidence bundle. When Linux and macOS bake-in runs were captured under different roots, normalize them into one bundle with `normalize-bake-in-entry` and `normalize-rollback-entry` before calling `assemble-manifest --approver <release-approver>`.

Generate final reference-scan evidence with `scripts/selfhost/retirement_reference_scan.py` after the removal classes are approved in the candidate manifest. The report format is `aicore-rust-reference-retirement-reference-scan-v1`; it must be attached as class evidence for `repository-wide reference scan` and must have no active docs, scripts, tests, workflow, `Makefile`, or `README.md` findings.

## CI and Release Gates

GitHub CI runs the self-host bootstrap gate in `.github/workflows/ci.yml` as `Self-Host Bootstrap (${{ matrix.os }})` on `ubuntu-latest` and `macos-latest`. The job installs `clang` on Linux, runs the host tool preflight, then runs the same command as on a local computer:

```bash
make selfhost-bootstrap
```

CI and release workflows use the budgets from `docs/selfhost/bootstrap-budgets.v1.json`. They set only the bootstrap process timeout so long runs can finish and report precise manifest budget failures:

```bash
AIC_SELFHOST_BOOTSTRAP_TIMEOUT=3600 make selfhost-bootstrap
```

The release workflow has a separate `Release Self-Host Bootstrap (${{ matrix.os }})` matrix for `ubuntu-latest` and `macos-latest`; release builds depend on that matrix succeeding. Local release validation uses the same host command contract through:

```bash
make release-preflight
```

`make release-preflight` runs the full local CI gate plus the self-host bootstrap gate for the current host before reproducibility and security checks.
It also runs `make selfhost-release-provenance` so local release dry runs produce the same self-host artifact metadata that CI uploads.
Release preflight then runs `make selfhost-default-build-check`, which checks that the evidence is complete, and that the self-host compiler still builds its own source.

Both CI and release workflows upload self-host artifacts even when the gate fails. Inspect these artifact names first:

- `selfhost-bootstrap-ubuntu-latest`
- `selfhost-bootstrap-macos-latest`
- `release-selfhost-bootstrap-ubuntu-latest`
- `release-selfhost-bootstrap-macos-latest`

Each artifact contains `target/selfhost-bootstrap/report.json`, `target/selfhost-bootstrap/performance-report.json`, `target/selfhost-bootstrap/performance-trend.json`, `target/selfhost-bootstrap/parity-report.json`, `target/selfhost-bootstrap/stage-matrix-report.json`, stage compiler outputs, parity artifacts, stage-matrix artifacts, and `target/selfhost-release/**` when those files were produced. The report `host`, `steps`, `reproducibility`, and `performance` fields are the primary evidence for platform details, stage exit codes, strip normalization, resource budgets, and readiness status. The release provenance file ties those reports to the canonical self-host compiler artifact, source commit, toolchain versions, and checksums.

For troubleshooting:

- Inspect `target/selfhost-bootstrap/report.json` for command lines, exit codes, timeouts, stdout/stderr, artifact paths, artifact sizes, SHA-256 digests, peak RSS, and resource-budget violations.
- Inspect `target/selfhost-bootstrap/performance-trend.json` for platform baselines, active budgets, observed top-level metrics, per-step metrics, and local budget overrides.
- Inspect `target/selfhost-bootstrap/stage-matrix-report.json` for package, package-member, workspace-probe, and core-example stage compiler results.
- Inspect `target/selfhost-release/provenance.json` and verify it with `python3 scripts/selfhost/release_provenance.py verify`.
- Run `target/selfhost-bootstrap/stage0/aic_selfhost check <package>` to isolate package-level front-end failures.
- Run `make selfhost-parity-candidate` to compare the two compilers without the bootstrap.
- Run `make selfhost-stage-matrix` to validate the latest stage compiler independently of bootstrap.
- A report with the status `experimental` proves no stage.
