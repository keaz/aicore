# Support and Incident Response Playbook

*For the maintainer of AICore.*

This runbook says what the project supports, how it corrects security problems, and how it handles an incident.

## Supported Versions

Source of truth:

- `docs/release/lts-policy.md`
- `docs/release/compatibility-matrix.json`

Only the newest version on `main` gets corrections. There is no branch with long support before version 1.0.

Policy gate:

```bash
python3 scripts/release/release_ops.py policy
```

## Security Problems

- Reports come as private vulnerability reports of GitHub, as [SECURITY.md](../../SECURITY.md) says. A maintainer finds them in the tab **Security** of the repository, under **Advisories**.
- A confirmed problem goes before other work. The project promises no number of days.
- Work on the correction in the private fork of the advisory, so that the problem stays private until the correction is in `main` and in a release.
- Then publish the advisory, and add the correction to [the changes](../../changes/README.md) of the next version.

## Incident Classes

- release integrity incident (checksum or attestation mismatch)
- policy drift incident (missing documents for compatibility or support)
- sandbox escape or policy bypass incident
- migration regression incident

## Response Workflow

1. Detect and classify severity.
2. Capture telemetry and trace ids (`LIYANA_TRACE_ID`, `LIYANA_TELEMETRY_PATH`).
3. Publish no release until the problem is clear.
4. Reproduce with deterministic commands:
   - `make security-audit`
   - `python3 scripts/release/release_ops.py policy`
5. Mitigate and validate fix in CI (`make ci`, `make test-e9`).
6. Publish incident note with root cause and prevention action.

## Migration Rollback Trigger

If migration output introduces production regression:

1. restore from source control baseline
2. rerun migration in dry-run mode for analysis
3. isolate high-risk edit classes from report (`high_risk_edits`)
4. roll forward with reviewed manual patch instead of blind apply
