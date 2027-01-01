# Diagnostics Loop Recipe

*For AI agents that write Liyana programs.*

## Goal

Triage failures quickly with machine-readable diagnostics and deterministic remediation steps.

## Protocol Example

- Check envelope: `examples/agent/protocol_check.json`
- Fix envelope: `examples/agent/protocol_fix.json`
- CLI contract envelope: `liyana contract --json`

## Workflow

1. Capture structured diagnostics.
2. Explain primary code(s).
3. Validate current CLI contract/protocol compatibility before automated retries.
4. For effect/capability/protocol issues (`E2001`-`E2009`), run one deterministic remediation pass:
   - `liyana suggest-effects <file>`
   - `liyana diag apply-fixes <file> --json`
   - `liyana check <file> --json`
   - Missing imports (`E1300`, `E1301`, `E1304`, `E1313`, `E2102`) and non-exhaustive matches (`E1246`-`E1249`, `E1290`) are fixed in the same pass: the match fix adds `unreachable(..)` arms and declares `panic` where needed. Replace those calls with real handling afterwards.
   - Read `applied_count` and `skipped[]`: each skipped entry names a diagnostic to fix by hand. `ok: false` with `applied_count: 0` means the pass could fix nothing.
5. For test failures, capture and replay:
   - `liyana test <path> --json` (read `.replay.replay_id` + `.replay.artifact_path` on failures)
   - `liyana test <path> --replay <id|artifact> --json`

## Fallback Behavior

- If diagnostics are noisy: sort by severity/code and address the first root cause.
- If unknown diagnostic codes appear: treat as tooling-version mismatch and verify contract.
- If protocol mismatch is reported: negotiate supported versions via `--accept-version`.

## Docs Test

<!-- docs-test:start -->
! liyana check examples/e7/diag_errors.liy --json
liyana explain E2001 --json
! liyana suggest-effects examples/e7/suggest_effects_demo.liy
liyana diag apply-fixes examples/e7/suggest_effects_demo.liy --dry-run --json
liyana contract --json
! liyana test examples/test/replay_failure.liy --seed 777 --json
<!-- docs-test:end -->
