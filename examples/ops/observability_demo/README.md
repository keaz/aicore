# Observability Demo

This example demonstrates telemetry capture and trace correlation (`OPS-T3`).

## Run with telemetry enabled

```bash
LIYANA_TRACE_ID=demo-trace-001 \
LIYANA_TELEMETRY_PATH=target/ops/telemetry-demo.jsonl \
liyana run examples/ops/observability_demo/main.aic --sandbox none
```

## Capture frontend telemetry on check

```bash
LIYANA_TRACE_ID=demo-trace-002 \
LIYANA_TELEMETRY_PATH=target/ops/telemetry-check.jsonl \
liyana check examples/ops/observability_demo/main.aic
```

## Inspect events

Telemetry is newline-delimited JSON (`jsonl`) and follows schema `docs/security-ops/telemetry.schema.json`.
