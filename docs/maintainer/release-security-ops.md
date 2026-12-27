# Release Security and Operations (E9)

*For the maintainer of AICore.*

This document defines the production release controls for AICore.

## Scope

E9 covers:

1. Reproducible release inputs and deterministic manifests
2. CI/CD release automation and artifact publishing
3. SBOM generation, checksums and attestations that everybody can check
4. Security audit checks and threat-model enforcement
5. Sandboxed runtime execution profiles
6. Compatibility and migration policy checks
7. The support policy and its machine-readable matrix

## Commands

The commands for the release of AICore itself are scripts of this repository, in `scripts/release/`. `aic` has no commands for them.

### Reproducibility manifest

Generate deterministic source manifest:

```bash
python3 scripts/release/release_ops.py manifest --output target/release/repro-manifest.json --source-date-epoch 1700000000
```

The manifest has the files that git tracks, with their content in the checkout. So files of a build, of an editor or of another session do not change it. Self-host native reproducibility uses platform artifact normalization outside this source manifest: Linux uses `strip --strip-all`, and macOS uses `strip -S -x` after Mach-O outputs are ad-hoc signed. The self-host bootstrap report also records manifest-backed resource budgets and observed duration, artifact-size, reproducibility-duration, and child peak-RSS values; release readiness requires `performance.ok` to be `true` with no CI/release budget overrides.

Self-host release provenance is generated after the bootstrap gate:

```bash
make selfhost-release-provenance
```

This writes `target/selfhost-release/provenance.json`, `target/selfhost-release/selfhost-release-checksums.sha256`, and the canonical `target/selfhost-release/aicore-selfhost-compiler-<platform>-<arch>` artifact. The provenance format is `aicore-selfhost-release-provenance-v1`; it records source commit, toolchain versions, stage0/stage1/stage2 raw and normalized digests, bootstrap/parity/stage-matrix/performance reports, and the reproducibility result.

Verify against checked-in/output manifest:

```bash
python3 scripts/release/release_ops.py verify-manifest --manifest target/release/repro-manifest.json
```

### SBOM

Generate SBOM from `Cargo.toml` + `Cargo.lock`:

```bash
python3 scripts/release/release_ops.py sbom --output target/release/sbom.json --source-date-epoch 1700000000
```

### Checksums and attestations

A release has one `SHA256SUMS` for all files, and an attestation of GitHub for the files of each system. A user needs no secret for the check: [Check And Install A Download](../release/verify-download.md). How the workflow makes the files is in [Release Files And Systems](../release/matrix.md).

The self-host compiler has its own provenance file:

```bash
python3 scripts/selfhost/release_provenance.py verify \
  --provenance target/selfhost-release/provenance.json
```

### Security audit

```bash
make security-audit
```

Checks include:

- threat model document exists and has required sections
- `rustc` accepts no `unsafe` code in the compiler: `src/main.rs` has `#![forbid(unsafe_code)]`, and `src/lib.rs` has `#![deny(unsafe_code)]`. Three places of the library allow it, each with a comment that says why it is safe. `UNSAFE_PLACES` in the script counts them, so a new one needs a change there
- workflow action refs are pinned (no `@main`/`@master`)
- release workflow has `permissions`, `concurrency`, and `--locked` build usage

### Release policy

Check that the documents and workflows of a release are there, that the workflows run this check, and that the table for scripts agrees with the [support policy](../release/lts-policy.md):

```bash
python3 scripts/release/release_ops.py policy
```

### Guided migration

Run deterministic migration analysis:

```bash
aic migrate examples/ops/migration_v1_to_v2 --dry-run --json
```

Apply known migrations and persist a report:

```bash
aic migrate examples/ops/migration_v1_to_v2 --report target/ops/migration-report.json
```

`aic migrate` changes only files of the project. The folders that `aic` writes, such as `.aic-checkpoints/` and `.aic-cache/`, and the programs that `aic build` wrote stay as they are. So `aic checkpoint create` before a migration gives you a way back.

## Sandbox Profiles

`aic run` supports sandbox profiles:

```bash
aic run examples/option_match.aic --sandbox none
aic run examples/option_match.aic --sandbox ci
aic run examples/option_match.aic --sandbox strict
aic run examples/ops/sandbox_profiles/fs_blocked_demo.aic --sandbox-config examples/ops/sandbox_profiles/profiles/strict.json
```

Profile policy:

- `none`: no additional resource limits
- `ci`: moderate limits (CPU, memory, file size, open files, process count)
- `strict`: tighter limits for untrusted samples

Linux implementation uses `prlimit`.

Custom profile format is JSON with `profile`, `permissions`, and optional `limits`:

```json
{
  "profile": "ops-test",
  "permissions": { "fs": false, "net": false, "proc": false, "time": false },
  "limits": {
    "profile": "ops-test",
    "cpu_seconds": 10,
    "memory_bytes": 536870912,
    "file_bytes": 33554432,
    "max_open_files": 128,
    "max_processes": 32
  }
}
```

Disallowed runtime operations emit machine-readable diagnostics on stderr:

```json
{"code":"sandbox_policy_violation","trace_id":"ops-trace-001","profile":"ops-test","domain":"fs","operation":"read_text"}
```

The program cannot change its own policy, and `aic run` refuses a program with C code when the policy denies something (`E5041`). Other programs, such as a shell, go around it: see [sandbox operations](../security-ops/sandbox-operations.md).

## Observability Telemetry

Enable structured telemetry events for compiler/runtime phases:

```bash
AIC_TRACE_ID=ops-trace-001 \
AIC_TELEMETRY_PATH=target/ops/telemetry.jsonl \
aic check examples/ops/observability_demo/main.aic
```

Telemetry schema and runbook:

- `docs/security-ops/telemetry.schema.json`
- `docs/security-ops/telemetry.md`
- `docs/security-ops/migration.md`
- `docs/security-ops/release-runbook.md`
- `docs/security-ops/sandbox-operations.md`
- `docs/security-ops/incident-response.md`

## Local CI Integration

Use these targets before publishing:

```bash
make security-audit
make repro-check
make test-e9
make selfhost-bootstrap
make selfhost-release-provenance
make selfhost-default-build-check
make release-preflight
python3 scripts/release/release_ops.py policy
```

`make ci` also runs E9 checks. `make release-preflight` is the local release-readiness target and includes the gates of the self-host [demonstrator](../selfhost/README.md) for the current host: the bootstrap, its provenance, and the build of its own source, which checks the evidence of the gates. A release for users does not have the self-host compiler.

## GitHub Actions

- `.github/workflows/ci.yml` runs `make test-e9`, `make security-audit`, and `make repro-check`.
- `.github/workflows/ci.yml` also runs `Self-Host Bootstrap (${{ matrix.os }})` on Linux and macOS, runs `make selfhost-release-provenance`, and uploads `target/selfhost-bootstrap/report.json`, `performance-report.json`, `performance-trend.json`, parity, stage-matrix artifacts, and `target/selfhost-release/**`.
- `.github/workflows/release.yml` builds release artifacts and publishes checksums + metadata, with the release policy, `Release Self-Host Bootstrap (${{ matrix.os }})`, the self-host release provenance, and the build with the self-host compiler on Linux and macOS as gates.
- `.github/workflows/security.yml` runs scheduled and on-demand security audit checks, and the check of the support policy.
- `docs/release/matrix.md` documents the cross-platform release matrix and verification workflow.
- `docs/release/lts-policy.md` and `docs/release/compatibility-matrix.json` say which versions and systems are supported.
