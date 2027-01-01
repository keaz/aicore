# Support Policy

*For users of Liyana.*

This page says which versions of Liyana get corrections, and on which systems the project tests it. It has only promises that the project keeps today. The rules for changes that break programs are in the [compatibility policy](../compatibility-migration-policy.md).

## Supported Versions

| Branch | Channel | Versions that get corrections |
|---|---|---|
| `main` | `active` | Only the newest one |

There is no branch with long support, and an older version gets no corrections. A correction is a part of the next version, so an update is the way to get it. A version `0.x` can have changes that break programs. The [change log](../../CHANGELOG.md) names them.

Longer support is a decision for version 1.0.

## Corrections for Security Problems

A security problem is corrected as soon as possible, before other work. The project promises no number of days. [SECURITY.md](../../SECURITY.md) says how to report a problem in private.

## Supported Systems

| Target | State |
|---|---|
| `linux-x64` | Supported: CI runs all tests on it |
| `macos-arm64` | Supported: CI runs the tests of programs and the compiler in Liyana on it, and the maintainers run all tests before a push |
| Linux on ARM, macOS on Intel | `liyana` can be built from source. The project makes no download for it, and CI does not test it |
| Windows | Not supported at the moment. The tests do not pass, and a panic runs no `drop` methods there |

## How CI Checks This Page

For scripts, the policy is also in `docs/release/compatibility-matrix.json`. This command fails when that file has a branch or a system that this page does not name, or a promise of a new kind, such as a number of days:

```bash
python3 scripts/release/release_ops.py policy
```

The workflows `ci.yml`, `release.yml` and `security.yml` in `.github/workflows/` run it.

## Change This Page

1. Change this page and `docs/release/compatibility-matrix.json`.
2. For a promise of a new kind, add its name to `BRANCH_FIELDS` in `scripts/release/release_ops.py`.
3. Run `python3 scripts/release/release_ops.py policy` and `make test-e9`.
