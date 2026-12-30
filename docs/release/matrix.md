# Release Files And Systems

*For users of AICore.*

This page is for the people who make a release of AICore. The page for users is [Check And Install A Download](verify-download.md).

## Systems

| Name | Built on | Checked on |
|---|---|---|
| `linux-x64` | `ubuntu-22.04` | `ubuntu-24.04` and `ubuntu-latest` |
| `macos-arm64` | `macos-latest` | `macos-latest` |

The workflow takes the name from the runner. There is no file for a Mac with an Intel processor.

A program can need the glibc of the system that built it. So Linux builds on the oldest runner of GitHub, which has glibc 2.35. GitHub [removes this runner](https://github.com/actions/runner-images/issues/14254) on 2027-04-17, and its jobs fail on some days from 2027-03-23. Before that, choose the next one, and change the version in [Check And Install A Download](verify-download.md) and in the change log.

A release has no file for Windows and does not wait for it, because Windows is [not supported](lts-policy.md#supported-systems). A run by hand with the option `windows` builds and checks `windows-x64` too. The same option of `ci.yml` runs the tests for Windows.

## Files

| File | Content |
|---|---|
| `aicore-<tag>-<system>.tar.gz` | One folder with `aic`, the two licenses, `COPYRIGHT.md`, `THIRD-PARTY-LICENSES.txt` and `RUST-LIBRARY-LICENSES.html` |
| `repro-manifest-<system>.json` | The checksums of the source files |
| `sbom-<system>.json` | The packages of `Cargo.lock` |
| `SHA256SUMS` | The checksums of all files above, for all systems |
| `attestations.jsonl` | One attestation for each system, made by GitHub |

The attestation is the only signature. It needs no secret of this repository, and everybody can check it.

## Licenses Of Other Software

`scripts/release/third_party_licenses.py` writes `THIRD-PARTY-LICENSES.txt` from `Cargo.lock` and the sources that `cargo` already has. It takes the packages that are linked into `aic` on that system, and not the ones that only build or test it. It stops with the name of the package in these cases:

- The license is not in the list `ACCEPTED` of the script. Read the license before you add it: it must allow that `aic` is under `MIT OR Apache-2.0`.
- The source has no file with the text of the license. Look for the text in the repository of the package.

`make test-e9`, and so `make ci`, runs it without the network. So a new dependency with a problem shows up before a release. `RUST-LIBRARY-LICENSES.html` is a copy of the file that the Rust toolchain has for its standard library.

## Workflow

`.github/workflows/release.yml` runs for a tag that begins with `v`:

1. `release-preflight` checks the version and the change log, and runs the gates. `release-packages` builds the packages of `scripts/ci/packages.txt` with the new compiler, so a release never breaks a package without a word.
2. `release-build` builds the program on each system, packs it and asks GitHub for the attestation in the same job. Only this job can get one (`id-token: write`, `attestations: write`).
3. `release-files` puts the files of all systems together and writes `SHA256SUMS`, `attestations.jsonl` and the text of the release: the section of the version in `CHANGELOG.md`, and how a user checks a download.
4. `release-check` takes exactly these files and does on each system what the page for users says: checksum, attestation, installation, first program. Then it builds and runs `examples/io/http_exchange.aic`, where a client asks a server over HTTP. It has no token, no secret and no sources of the compiler, and the home folder is empty.
5. `release-publish` publishes the same files, and only when all checks passed.

The tag has to be the version of `Cargo.toml` with a `v` before it, or `release-check` fails.

A run that somebody starts by hand (`workflow_dispatch`) does the steps 1 to 4 with the version `vtest-<number>`. It makes no attestation and publishes nothing.

## Make A Release

Only a maintainer who may publish does this. A tag starts the release, and a published version cannot be taken back.

1. The commit is on `main`, and `ci.yml` is green for it.
2. Test the workflow without a release, and wait until it is green. It takes some hours:

   ```bash
   gh workflow run release.yml --repo keaz/aicore --ref main
   gh run list --repo keaz/aicore --workflow release.yml --limit 1
   ```

3. Set the version in `Cargo.toml`, and run `make port-tables`, because the new compiler has the version too. The stored output `examples/agent/protocol_trust.json` has it as well. So have two sources of the [corpus](../selfhost/port-plan.md#the-corpus): run `make port-corpus TEST=e7_cli_tests` and `make port-corpus TEST=installed_std_tests`. Then move the files of [`changes/`](../../changes/README.md) into `CHANGELOG.md`, with the date of the release, and read the new section. The second command shows the text of the release, and fails when something is missing:

   ```bash
   python3 scripts/release/release_files.py collect --version v0.2.0 --date 2026-12-31
   python3 scripts/release/release_files.py changes --version v0.2.0 --repository keaz/aicore
   ```

4. Commit the change, push it, and wait for `ci.yml`.
5. Make the tag on this commit, and push only the tag:

   ```bash
   git tag -a v0.2.0 -m "AICore 0.2.0"
   git push origin v0.2.0
   ```

6. When `release-publish` is green, do the commands of [Check And Install A Download](verify-download.md) with the published files.

When a job fails before `release-publish`, nothing is published. For a failure of GitHub, such as a runner that does not start, repeat only the failed jobs: `gh run rerun <run> --failed`. For a test run by hand, `repeat-lost-jobs.yml` does this by itself; for a tag, a maintainer decides. For a defect, correct it on `main`, and remove the tag before you make it again. When the release is published, do not move its tag. Make a new version.

## Local Check

This makes and checks the files of the system that you use, without the attestation. `TMPDIR` must not be in a build folder of `cargo`, because `aic` counts as not installed there:

```bash
cargo build --release --locked --bin aic
python3 scripts/release/release_files.py pack --program target/release/aic \
  --version vtest-1 --target macos-arm64 --output dist/release
python3 scripts/release/release_files.py sums dist/release
scripts/release/check_download.sh --no-attestation dist/release vtest-1 macos-arm64
```

`make test-e9` tests the same scripts, also with files that somebody changed.
