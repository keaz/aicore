# Runbook For The Self-Host Gates

This page is for the maintainers of AICore. It says how to run and to repair the gates of the self-host compiler in `compiler/aic/`.

That compiler is a frozen demonstrator. It is not a compiler for user programs ([what it can and cannot do](README.md#what-it-can-and-cannot-do)), and no gate of this page changes that. "Supported" in the name of this file and in the names of modes and reports means "the evidence of the bootstrap is complete" ([why the names stay](port-decision.md#the-names-supported-and-default)).

The page covers only the core compiler, the files of the bootstrap, the comparison with the Rust compiler and the evidence for issues about self-hosting. Libraries, editors, services and packages have their own work.

## Operating Modes

| Mode | Meaning | Use | Gate |
|---|---|---|---|
| `experimental` | The self-host compiler builds an input, also when evidence is missing. `aic build` prints a warning. | Examination of the demonstrator | `make selfhost-bootstrap-report` |
| `supported` | The evidence is complete on this Linux or macOS computer. | Builds of the source in `compiler/aic/`, evidence for CI and for a release | `make selfhost-bootstrap` and `make selfhost-release-provenance` |
| `default` | The same, with the approval of the maintainers. | The build of `compiler/aic/tools/aic_selfhost` | The gate above and `--approve-default` |
| `reference`, `fallback` | The Rust compiler. | Every program, and the self-host source when a gate fails | None |

`aic build compiler/aic/tools/aic_selfhost -o <artifact>` uses the self-host compiler without a mode, when the evidence is there. This is the only such build. With options for the target, the artifact, links, debug information, release, optimization, offline builds, the hash or the manifest, the Rust compiler builds this source too.

Every other input gets the Rust compiler. `aic build` refuses `supported`, `selfhost` and `default` for each input outside of `compiler/aic/`, with exit code 2.

## Clean Checkout Readiness Path

From a clean checkout on Linux or macOS, run these commands in order:

```bash
cargo build --locked
cargo test --locked --test selfhost_parity_tests
make docs-check
make examples-check
make examples-run
make selfhost-parity-candidate
make selfhost-bootstrap
make selfhost-release-provenance
make selfhost-default-mode-check
make selfhost-default-build-check
make selfhost-retirement-audit
make release-preflight
make ci
```

For long local runs like the ones in CI, keep the budgets of the repository and only extend the process timeout:

```bash
AIC_SELFHOST_BOOTSTRAP_TIMEOUT=3600 make selfhost-bootstrap
```

Do not set resource-budget override variables for release evidence. The gate needs the values from `docs/selfhost/bootstrap-budgets.v1.json`.

Check the evidence for a mode with:

```bash
aic release selfhost-mode --mode reference --check --json
aic release selfhost-mode --mode supported --check
aic release selfhost-mode --mode default --check --approve-default
```

`reference` and `fallback` need no evidence, because the Rust compiler does the work. `supported` needs the reports of the bootstrap, the comparison, the packages, the performance and the provenance. `default` also needs the approval, which the gates for a release give with `--approve-default`.

To choose the compiler for the self-host source:

```bash
AIC_COMPILER_MODE=fallback aic build compiler/aic/tools/aic_selfhost -o target/aic_selfhost_candidate
AIC_SELFHOST_COMPILER=target/selfhost-release/aicore-selfhost-compiler-<platform>-<arch> \
  aic build compiler/aic/tools/aic_selfhost -o target/aic_selfhost_next --compiler-mode supported
aic build compiler/aic/tools/aic_selfhost -o target/selfhost-default/aic_selfhost
```

The first command uses the Rust compiler. The second one uses the named self-host compiler, and the third one the self-host compiler of the last bootstrap.

Use this scanner before closing a self-hosting issue. It intentionally builds the pattern from adjacent shell strings so the runbook does not match itself:

```bash
AIC_MARKER_PATTERN='TO''DO|du''mmy|st''ub|un''implemented|panic\("to''do|FIX''ME'
rg -n "$AIC_MARKER_PATTERN" <touched paths>
```

The scan must produce no output for the touched documentation, scripts, tests, compiler packages, and workflow files.

## Host Setup

Linux prerequisites:

```bash
command -v cargo
command -v clang
command -v strip
```

On Debian or Ubuntu runners, install the native toolchain with:

```bash
sudo apt-get update
sudo apt-get install -y build-essential clang binutils
```

Linux normalization uses:

```bash
strip --strip-all
```

macOS prerequisites:

```bash
xcode-select --install
command -v cargo
xcrun --find clang
command -v strip
command -v codesign
codesign --version
```

macOS normalization uses:

```bash
strip -S -x
```

The self-host materializer ad-hoc signs Mach-O outputs with `codesign --force --sign -` after `clang` links them. If a locally produced executable hangs before it reaches AICore argument handling and stack traces show `_dyld_start`, treat it as a macOS host approval or signing problem first:

```bash
spctl developer-mode enable-terminal
codesign --force --sign - target/selfhost-bootstrap/stage2/aic_selfhost
target/selfhost-bootstrap/stage2/aic_selfhost --help
```

Then approve the terminal application in System Settings > Privacy & Security > Developer Tools, restart the terminal or Codex session, and rerun `make selfhost-bootstrap`. If `target/debug/aic --help` also hangs in `_dyld_start`, verify Xcode Command Line Tools, host approval, and quarantine attributes before debugging compiler logic.

## Report Artifacts

`make selfhost-bootstrap` writes the primary report and companion evidence under `target/selfhost-bootstrap/`:

```text
target/selfhost-bootstrap/report.json
target/selfhost-bootstrap/parity-report.json
target/selfhost-bootstrap/stage-matrix-report.json
target/selfhost-bootstrap/performance-report.json
target/selfhost-bootstrap/performance-trend.json
target/selfhost-bootstrap/stage0/aic_selfhost
target/selfhost-bootstrap/stage1/aic_selfhost
target/selfhost-bootstrap/stage2/aic_selfhost
```

Release provenance writes the release evidence under `target/selfhost-release/`:

```text
target/selfhost-release/provenance.json
target/selfhost-release/provenance.json.sha256
target/selfhost-release/selfhost-release-checksums.sha256
target/selfhost-release/aicore-selfhost-compiler-<platform>-<arch>
target/selfhost-release/aicore-selfhost-compiler-<platform>-<arch>.sha256
```

Use these inspection commands during review:

```bash
jq '{status, ready, host, reproducibility, performance}' target/selfhost-bootstrap/report.json
jq '.comparisons[] | select(.status != "match")' target/selfhost-bootstrap/parity-report.json
jq '.cases[] | select(.ok == false)' target/selfhost-bootstrap/stage-matrix-report.json
jq '{validation, canonical_artifact, stage_artifacts}' target/selfhost-release/provenance.json
python3 scripts/selfhost/release_provenance.py verify --provenance target/selfhost-release/provenance.json
shasum -a 256 -c target/selfhost-release/selfhost-release-checksums.sha256
```

On Linux, `sha256sum -c target/selfhost-release/selfhost-release-checksums.sha256` is equivalent to the `shasum` command.

## Failure Triage

Start with `target/selfhost-bootstrap/report.json`. The `host-preflight` step records missing host tools and platform details. Each build, parity, stage-matrix, performance, and reproducibility step records command lines, exit codes, timeouts, stdout/stderr, artifact paths, artifact sizes, SHA-256 values, and child peak RSS where available.

Use this triage order:

1. Host preflight failure: install or approve `cargo`, `clang`, `strip`, and macOS `codesign`; rerun `make selfhost-bootstrap`.
2. Stage0 failure: run `cargo run --quiet --bin aic -- check compiler/aic/tools/aic_selfhost --max-errors 240`.
3. Stage1 or stage2 failure: run the previous stage compiler directly against `compiler/aic/tools/aic_selfhost` and inspect the recorded stdout/stderr in `report.json`.
4. Parity failure: run `make selfhost-parity-candidate`, then inspect `target/selfhost-parity-candidate/report.json` for mismatched actions, diagnostic codes, JSON fingerprints, or artifact paths.
5. Stage matrix failure: run `make selfhost-stage-matrix`, then inspect `target/selfhost-stage-matrix/report.json` and the failing package path.
6. Performance failure: inspect `target/selfhost-bootstrap/performance-trend.json` for the violated metric, host baseline, active budget, and local overrides.
7. Reproducibility failure: compare the raw and normalized stage1/stage2 digests in `report.json`; on Linux verify `strip --strip-all`, and on macOS verify `strip -S -x` plus ad-hoc signing.
8. Provenance failure: rerun `make selfhost-release-provenance`, then verify `target/selfhost-release/provenance.json` against all stage artifacts and reports.

Do not replace a failing stage artifact with a Rust-reference artifact, skip a failing report, or treat a missing report as success. That creates release evidence that cannot be reproduced.

## Fallback And Rollback

When the self-host gate fails, nothing changes for users, because the Rust compiler builds their programs:

```bash
cargo run --quiet --bin aic -- check <path>
cargo run --quiet --bin aic -- build <path> -o <artifact>
```

Keep the failing self-host issue open, attach the failing report paths or CI artifact links, and correct the cause.

Rollback is required when a promoted self-host artifact or workflow gate is found to be unsafe after promotion:

1. Stop promotion of the affected release artifact.
2. Revert the default selection or workflow promotion in a focused change.
3. Preserve the failing `target/selfhost-bootstrap/**` and `target/selfhost-release/**` artifacts.
4. Open a follow-up issue with the failing report digest, platform, toolchain versions, and rollback commit.
5. Rerun `make ci` and the bootstrap gate before restoring release promotion.

Fallback validation command:

```bash
AIC_COMPILER_MODE=fallback aic build examples/e5/hello_int.aic -o target/selfhost-fallback-check
aic release selfhost-mode --mode fallback --check --json
```

Default compiler source validation command:

```bash
aic release selfhost-mode --mode default --check --approve-default
aic build compiler/aic/tools/aic_selfhost -o target/selfhost-default/aic_selfhost
```

## Rust Reference Retirement Audit

The Rust compiler stays until milestone S5 of the [port](port-decision.md#milestones). No gate of this page approves its removal.

Run the retirement inventory audit before making or reviewing issue `#419` changes:

```bash
make selfhost-retirement-audit
```

The report is written to:

```text
target/selfhost-retirement/report.json
```

The audit passes when the manifest, decision record, docs, rollback commands, rollback validation schema, active paths, tracked Rust/Cargo path classifications, and every `retirement_decision` entry are internally consistent. It intentionally reports `removal_allowed=false` until approval, bake-in evidence, rollback validation evidence, and every replacement or retained-role decision is complete.

Passing bake-in evidence must include `make release-preflight`, `make ci`, the source commit, a bootstrap report with a matching `sha256:` digest, release provenance with a matching `sha256:` digest, and the controlled default compiler-source build artifact with a matching `sha256:` digest. Failed evidence can be recorded for history, but it does not count toward Linux/macOS bake-in.

After a successful platform `make release-preflight`, run `make selfhost-retirement-bake-in-evidence` to generate `target/selfhost-retirement/bake-in-<platform>.json`, a candidate manifest, and a candidate audit report from the actual local release outputs. The target intentionally fails when those outputs are missing or stale for the current source commit.

Rollback evidence must be recorded under `rollback.validation_evidence`. A valid entry records the tag or branch and commit used to restore the Rust reference, the exact checkout command covering every `rollback.restore_paths` entry, `cargo build --locked`, `make selfhost-retirement-audit`, and matching `sha256:` digests for the cargo build log, retirement audit report, and clean marker scan report.

After the rollback source tag or branch is created, validate it with `AIC_SELFHOST_ROLLBACK_REF=<last-rust-reference-tag-or-branch> make selfhost-retirement-rollback-evidence`. The target performs the restore in a temporary worktree and writes `target/selfhost-retirement/rollback-entry.json`, `candidate-manifest-rollback.json`, and `candidate-report-rollback.json` from the actual build, audit, and marker-scan outputs.

Class decision evidence is recorded under each `rust_path_classes[*].retirement_decision`. Reference compiler classes use `intent=remove-after-replacement`; retained host/tooling/test classes use `intent=retain-non-reference` with a named non-reference role. A class decision stays blocked until every command listed in `required_replacement_evidence` has a matching report and checksum. Report-producing commands must use their real report formats: `aicore-selfhost-parity-v1`, `aicore-selfhost-bootstrap-v1`, and `aicore-selfhost-stage-matrix-v1`. When a final manifest is marked `retired`, approved removal-class file patterns must be absent from the repository.

Use `scripts/selfhost/retirement_evidence.py` after the real commands have run to generate checksum-bearing bake-in, rollback, and class decision entries. The helper can assemble a candidate manifest under `target/selfhost-retirement/` for review, but the approved manifest must still pass `python3 scripts/selfhost/retirement_audit.py --require-approved` before issue `#419` can close.

If release evidence is stored as a separate artifact bundle, pass `--path-base <bundle>` when creating evidence entries and use `python3 scripts/selfhost/retirement_audit.py --evidence-root <bundle>` when auditing the candidate manifest. Relative evidence paths are resolved inside that bundle while source paths and Rust inventory still resolve against the repository. When Linux and macOS evidence came from different worktree roots, first normalize each bake-in or rollback entry into the shared bundle with `scripts/selfhost/retirement_evidence.py normalize-bake-in-entry` and `scripts/selfhost/retirement_evidence.py normalize-rollback-entry`, then assemble the approved review manifest with `--approver <release-approver>`.

Before closing issue `#419`, run `scripts/selfhost/retirement_reference_scan.py` against the final candidate manifest and attach its `aicore-rust-reference-retirement-reference-scan-v1` report as evidence for the `repository-wide reference scan` command. The scan must target at least one approved removal class and must report no active references in docs, scripts, tests, workflows, `Makefile`, or `README.md`.

Use this command only when validating the final retirement decision:

```bash
python3 scripts/selfhost/retirement_audit.py --require-approved
```

That command must fail while the decision is deferred. Do not delete Rust reference source, remove fallback behavior, or close issue `#419` until it succeeds with an approved manifest and validated rollback evidence.

## Issue Closure Policy

Self-hosting issues remain open when any acceptance criterion is not fully implemented, when a placeholder path remains, when a scaffold-only implementation stands in for real behavior, when a fake success path is present, when a readiness case is skipped, or when the behaviour is missing on a platform that the issue names.

Before closing a self-hosting issue:

1. Confirm the issue Definition of Done and acceptance criteria are implemented in code or documentation.
2. Build the changed components.
3. Add or update tests for the changed behavior, including failure paths when code changes are involved.
4. Run targeted tests and `make ci`.
5. Run `make docs-check`, `make examples-check`, and `make examples-run` when docs or examples changed.
6. Run `make selfhost-bootstrap` or reference the latest validated report when the documented command contract is unchanged.
7. Run `make selfhost-release-provenance` when release evidence or artifact provenance is affected.
8. Run the marker scanner from this runbook over touched paths.
9. Commit and push only the related changes.
10. Post evidence on the GitHub issue, then close it.

## Evidence Comment Template

Use this template before closing self-hosting work:

```markdown
Implementation evidence:

- Commit: `<commit-sha>`
- Docs updated: `<paths>`
- Code/tests updated: `<paths or n/a>`
- Local build: `<command> -> passed`
- Targeted tests: `<commands> -> passed`
- Docs/examples: `make docs-check`, `make examples-check`, `make examples-run` -> passed
- Self-host bootstrap: `<make selfhost-bootstrap or latest validated report path and digest>` -> passed
- Release provenance: `<make selfhost-release-provenance or n/a>` -> passed
- CI gate: `make ci` -> passed
- Marker scan: `<scanner command and touched paths>` -> no output
- Reports: `<report paths, artifact names, or CI artifact links>`

Readiness decision:

- Mode: `<experimental | supported | default | fallback | rollback>`
- Default compiler status changed: `<yes/no>`
- Remaining work: `<none, or linked follow-up issues>`
```

`Default compiler status changed` is `no` until milestone S5. The compiler for programs is the Rust compiler.

The removal of the Rust compiler needs a separate issue with its own approval, tests, rollback plan, release notes, and verification evidence.

## CI And Release Evidence

CI uploads self-host evidence from `Self-Host Bootstrap (${{ matrix.os }})` as:

```text
selfhost-bootstrap-ubuntu-latest
selfhost-bootstrap-macos-latest
```

Release workflow uploads self-host evidence from `Release Self-Host Bootstrap (${{ matrix.os }})` as:

```text
release-selfhost-bootstrap-ubuntu-latest
release-selfhost-bootstrap-macos-latest
```

Review those artifacts before closing release-readiness issues. The release evidence is complete only when the bootstrap report is ready, the parity report passes, the stage matrix passes, performance budgets pass without overrides, reproducibility passes exactly or through the documented strip-normalization path, and release provenance verifies the canonical artifact and all required report checksums.
