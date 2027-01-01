# Liyana Threat Model

*For users of Liyana.*

## Scope

In scope:

- Compiler CLI execution (`liyana`)
- Frontend parsing/type/effect/contract analysis
- LLVM codegen and local native artifact creation
- Release metadata generation (manifest, SBOM, checksums, attestations)
- CI/CD automation workflows

Out of scope:

- Third-party registry or package trust decisions outside Liyana controls
- Host OS/kernel hardening controls not configured by this repository

## Assets

Primary assets:

- Source integrity (`src/`, `std/`, `docs/`, workflows)
- Release binaries and checksums
- SBOM and attestations of releases
- Diagnostic outputs consumed by automation agents

## Trust Boundaries

1. Developer workstation to repository boundary
2. CI runner to GitHub release boundary
3. Local untrusted program execution boundary (`liyana run` sandbox profiles)
4. Identity of the release workflow at GitHub, which signs the attestations

## Threat Scenarios

1. Source tampering between review and release
2. Supply-chain drift from lockfile changes or floating workflow action refs
3. Release artifact substitution after build
4. Running untrusted Liyana programs without resource isolation
5. Silent compatibility break that bypasses migration policy

## Mitigations

- Deterministic reproducibility manifest and verification (`manifest` and `verify-manifest` of `scripts/release/release_ops.py`)
- `--locked` builds in CI/release workflows
- SBOM generation from lockfile
- An attestation of GitHub for each release file, which names the repository, the workflow and the tag. Only the job that builds the files can get one, and the workflow checks the files like a user before it publishes them
- Workflow pinning checks and mandatory release hardening checks
- Sandbox profiles for runtime execution (`--sandbox ci|strict` on Linux)
- Compatibility policy checks for docs/workflows/migration command surfaces
- Local and CI gates: `make ci`, `make security-audit`, `make repro-check`

## Residual Risk

- An attestation proves which workflow and tag built a file. It does not prove that the source is good: a person who can push a tag can make a release.
- The check of an attestation trusts GitHub and Sigstore.
- The macOS program has no signature of Apple, so users take the quarantine mark away by hand.
- Linux-only enforcement for hard runtime limits (`prlimit`) leaves non-Linux profiles non-enforcing.
- The permissions of a sandbox policy (`fs`, `net`, `proc`, `time`) are checks of the runtime. `liyana run` refuses C code when the policy denies something (`E5041`). Other programs, such as a shell, go around the checks, see [sandbox operations](security-ops/sandbox-operations.md#what-the-sandbox-does-not-stop).
- Manual release operations can still bypass policy checks if workflows are not used.

Residual risks are accepted for the current stage. Look at them again before version 1.0. [SECURITY.md](../SECURITY.md) says how to report a security problem in private.

