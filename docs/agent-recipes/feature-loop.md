# Feature Loop Recipe

*For AI agents that write AICore programs.*

## Goal

Ship a feature with deterministic check/build behavior and runnable validation.

## Protocol Example

- Parse baseline: `examples/agent/protocol_parse.json`
- Build envelope: `examples/agent/protocol_build.json`
- Incremental daemon request sample: `examples/agent/incremental_demo/requests/check_build_shutdown.jsonl`

## Workflow

1. Verify baseline health.
2. Build an artifact with explicit output path.
3. Execute a runtime smoke to confirm behavior.

## Fallback Behavior

- If `check` fails: run diagnostics loop recipe first.
- If `build` fails: inspect diagnostics JSON and retry with `--debug-info`.
- If runtime smoke fails: keep artifact and capture stderr for triage before retry.

## Docs Test

<!-- docs-test:start -->
liyana check examples/e7/cli_smoke.liy
liyana build examples/e7/cli_smoke.liy --artifact obj -o target/agent-recipes/feature-loop.o
liyana run examples/e7/cli_smoke.liy
<!-- docs-test:end -->
