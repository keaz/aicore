# Release Files And Systems

This page is for the people who make a release of AICore. The page for users is [Check And Install A Download](verify-download.md).

## Systems

| Name | Runner of GitHub | Supported |
|---|---|---|
| `linux-x64` | `ubuntu-latest` | Yes |
| `macos-arm64` | `macos-latest` | Yes |
| `windows-x64` | `windows-latest` | No, see the [support policy](lts-policy.md#supported-systems) |

The workflow takes the name from the runner. There is no file for a Mac with an Intel processor.

## Files

| File | Content |
|---|---|
| `aicore-<tag>-<system>.tar.gz`, or `.zip` for Windows | One folder with `aic`, the two licenses, `COPYRIGHT.md`, `THIRD-PARTY-LICENSES.txt` and `RUST-LIBRARY-LICENSES.html` |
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

1. `release-preflight` and `release-selfhost-bootstrap` run the gates. `release-packages` builds the packages of `scripts/ci/packages.txt` with the new compiler, so a release never breaks a package without a word.
2. `release-build` builds the program on each system, packs it and asks GitHub for the attestation in the same job. Only this job can get one (`id-token: write`, `attestations: write`).
3. `release-files` puts the files of all systems together and writes `SHA256SUMS`, `attestations.jsonl` and the text of the release.
4. `release-check` takes exactly these files and does on each system what the page for users says: checksum, attestation, installation, first program. It has no token and no secret.
5. `release-publish` publishes the same files, and only when all checks passed.

The tag has to be the version of `Cargo.toml` with a `v` before it, or `release-check` fails.

A run that somebody starts by hand (`workflow_dispatch`) does the steps 1 to 4 with the version `vtest-<number>`. It makes no attestation and publishes nothing.

## Local Check

This makes and checks the files of the system that you use, without the attestation:

```bash
cargo build --release --locked --bin aic
python3 scripts/release/release_files.py pack --program target/release/aic \
  --version vtest-1 --target macos-arm64 --output dist/release
python3 scripts/release/release_files.py sums dist/release
scripts/release/check_download.sh --no-attestation dist/release vtest-1 macos-arm64
```

`make test-e9` tests the same scripts, also with files that somebody changed.
