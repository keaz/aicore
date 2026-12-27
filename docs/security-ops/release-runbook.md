# Release Runbook

*For the maintainer of AICore.*

This runbook describes how a release is checked, and what to do when a check fails. The steps to make one are in [Release Files And Systems](../release/matrix.md#make-a-release).

## Cross-Platform Pipeline

Release matrix is defined in `.github/workflows/release.yml` and `docs/release/matrix.md`:

- `linux-x64`
- `macos-arm64`

Each target produces an archive, a reproducibility manifest and an SBOM, with an attestation of GitHub for all three. One `SHA256SUMS` covers all targets.

Self-host compiler bootstrap artifacts are checked separately from the source reproducibility manifest. Linux bootstrap normalization uses `strip --strip-all`; macOS bootstrap normalization uses `strip -S -x` and requires ad-hoc signed Mach-O outputs from the self-host materializer. The bootstrap report must also pass its resource budgets (`performance.ok == true`) for duration, artifact size, and child peak RSS. Release review additionally requires `target/selfhost-release/provenance.json`, which ties the canonical `aicore-selfhost-compiler-<platform>-<arch>` artifact to the source commit, stage0/stage1/stage2 checksums, parity report, stage-matrix report, performance reports, and reproducibility result.

## Local Dry-Run Commands

```bash
python3 scripts/release/release_ops.py manifest --output target/release/repro-manifest.json --source-date-epoch 1700000000
python3 scripts/release/release_ops.py sbom --output target/release/sbom.json --source-date-epoch 1700000000
python3 scripts/release/release_ops.py policy
make security-audit
make selfhost-bootstrap
make selfhost-release-provenance
make selfhost-default-build-check
```

The reproducibility manifest has the files that git tracks.

## Checks Before Publishing

The workflow checks the files like a user before it publishes them. The steps, and a local run of them, are in `docs/release/matrix.md`. The commands for users are in `docs/release/verify-download.md`.

There is no key to keep or to change. The attestation uses a certificate that GitHub gives to the running workflow.

The self-host compiler is a [demonstrator](../selfhost/README.md) and not in the release. The files of its bootstrap have their own check:

```bash
python3 scripts/selfhost/release_provenance.py verify --provenance target/selfhost-release/provenance.json
```

## Failure Response

- `Version and change log` in `release-preflight`:
  - correct the date in `CHANGELOG.md` or the version in `Cargo.toml`, or collect the files of `changes/`; the message names the file
- checksum mismatch in `release-check`:
  - do not publish the files; run the workflow again for the same tag
- attestation failure in `release-check`:
  - do not publish the files, and do not leave options of the command out
  - compare the repository, the workflow and the tag in the message with the release
  - when they are right, the file changed after the build: treat it as an [incident](incident-response.md)
- a user reports that a check of a download fails:
  - repeat the commands of `docs/release/verify-download.md` with a new download
  - when they fail for you too, treat it as an [incident](incident-response.md)
- self-host provenance failure:
  - rerun `make selfhost-bootstrap`
  - verify `performance.ok == true` and budget overrides are empty
  - rerun `make selfhost-release-provenance`
  - compare `target/selfhost-release/selfhost-release-checksums.sha256` with the stage and report paths in `target/selfhost-release/provenance.json`
- self-host mode failure:
  - run `make selfhost-default-build-check`, which names each gate that did not pass, and builds the source of the self-host compiler with itself
  - verify `target/selfhost-bootstrap/report.json` is `supported-ready`
  - programs of users are not affected, because the Rust compiler builds them
- policy gate failure:
  - run `python3 scripts/release/release_ops.py policy`
  - fix missing docs/workflow gates before retry
