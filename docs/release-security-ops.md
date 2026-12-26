# Release Security and Operations (E9)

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

## CLI Commands

### Reproducibility manifest

Generate deterministic source manifest:

```bash
aic release manifest --root . --output target/release/repro-manifest.json --source-date-epoch 1700000000
```

The manifest records source inputs only. Local/generated directories such as `target`, `target-linux`, `.aic`, `.aic-cache`, `.aic-replay`, `.ci-local-bin`, `.vscode-test`, `dist`, `node_modules`, and local agent tooling (`.claude`, including other sessions' worktrees under `.claude/worktrees`, `.codex`, `graphify-out`) are excluded so release verification is not affected by self-host bootstrap artifacts, editor test downloads, local build output, or concurrent agent sessions. Self-host native reproducibility uses platform artifact normalization outside this source manifest: Linux uses `strip --strip-all`, and macOS uses `strip -S -x` after Mach-O outputs are ad-hoc signed. The self-host bootstrap report also records manifest-backed resource budgets and observed duration, artifact-size, reproducibility-duration, and child peak-RSS values; release readiness requires `performance.ok` to be `true` with no CI/release budget overrides.

Self-host release provenance is generated after the bootstrap gate:

```bash
make selfhost-release-provenance
```

This writes `target/selfhost-release/provenance.json`, `target/selfhost-release/selfhost-release-checksums.sha256`, and the canonical `target/selfhost-release/aicore-selfhost-compiler-<platform>-<arch>` artifact. The provenance format is `aicore-selfhost-release-provenance-v1`; it records source commit, toolchain versions, stage0/stage1/stage2 raw and normalized digests, bootstrap/parity/stage-matrix/performance reports, and the reproducibility result.

Verify against checked-in/output manifest:

```bash
aic release verify-manifest --root . --manifest target/release/repro-manifest.json
```

### SBOM

Generate SBOM from `Cargo.toml` + `Cargo.lock`:

```bash
aic release sbom --root . --output target/release/sbom.json --source-date-epoch 1700000000
```

### Checksums and attestations

A release has one `SHA256SUMS` for all files, and an attestation of GitHub for the files of each system. A user needs no secret for the check: [Check And Install A Download](release/verify-download.md). How the workflow makes the files is in [Release Files And Systems](release/matrix.md).

`aic` had the commands `release provenance` and `release verify-provenance` for a signature with a shared secret. They are gone, because only a person with the secret could check that signature.

The self-host compiler has its own provenance file:

```bash
python3 scripts/selfhost/release_provenance.py verify \
  --provenance target/selfhost-release/provenance.json
```

### Artifact checksum verification

Validate packaged release archives against `.sha256` files:

```bash
aic release verify-checksum \
  --artifact aicore-vX.Y.Z-linux-x64.tar.gz \
  --checksum aicore-vX.Y.Z-linux-x64.tar.gz.sha256
```

### Security audit

```bash
aic release security-audit --json
```

Checks include:

- threat model document exists and has required sections
- no `unsafe` token in `src/`
- workflow action refs are pinned (no `@main`/`@master`)
- release workflow has `permissions`, `concurrency`, and `--locked` build usage

### Compatibility policy

Show policy JSON:

```bash
aic release policy --json
```

Check required compatibility assets:

```bash
aic release policy --check
```

### Support policy

The [support policy](release/lts-policy.md) says which versions get corrections. Show it as JSON:

```bash
aic release lts --json
```

Check that the matrix has the same branches and promises as the policy, and that the workflows run this check:

```bash
aic release lts --check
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

The program cannot change its own policy. C functions and other programs go around it: see [sandbox operations](security-ops/sandbox-operations.md).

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
aic release selfhost-mode --mode supported --check
aic release selfhost-mode --mode default --check --approve-default
aic build compiler/aic/tools/aic_selfhost -o target/selfhost-default/aic_selfhost
make release-preflight
aic release lts --check
```

`make ci` also runs E9 checks. `make release-preflight` is the local release-readiness target and includes the gates of the self-host [demonstrator](selfhost/README.md) for the current host: the bootstrap, its provenance, the checks of its evidence, and the build of its own source. A release for users does not have the self-host compiler.

## GitHub Actions

- `.github/workflows/ci.yml` runs `make test-e9`, `make security-audit`, and `make repro-check`.
- `.github/workflows/ci.yml` also runs `Self-Host Bootstrap (${{ matrix.os }})` on Linux and macOS, runs `make selfhost-release-provenance`, and uploads `target/selfhost-bootstrap/report.json`, `performance-report.json`, `performance-trend.json`, parity, stage-matrix artifacts, and `target/selfhost-release/**`.
- `.github/workflows/release.yml` builds release artifacts and publishes checksums + metadata, with `release policy`, `release lts`, `Release Self-Host Bootstrap (${{ matrix.os }})`, self-host release provenance, and self-host mode Linux/macOS gates.
- `.github/workflows/security.yml` runs scheduled and on-demand security audit checks, and the check of the support policy.
- `docs/release/matrix.md` documents the cross-platform release matrix and verification workflow.
- `docs/release/lts-policy.md` and `docs/release/compatibility-matrix.json` say which versions and systems are supported.
