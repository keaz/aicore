# `liyana suggest-effects` workflow

Use `liyana suggest-effects` to inspect inferred transitive effects/capabilities and apply deterministic missing-authority fixes.

## 1) Inspect suggestions

```bash
liyana suggest-effects examples/e7/suggest_effects_demo.liy
```

Each suggestion includes:

- `function`
- `current_effects`
- `required_effects`
- `missing_effects`
- `current_capabilities`
- `required_capabilities`
- `missing_capabilities`
- `reason` (effect-to-call-chain explanation)
- `capability_reason` (capability-to-call-chain explanation)

## 2) Preview missing-authority fixes

```bash
liyana diag apply-fixes examples/e7/suggest_effects_demo.liy --dry-run --json
```

This emits deterministic edit plans for missing declared effects/capabilities diagnostics (`E2001`, `E2005`, `E2009`).

## 3) Apply fixes

```bash
liyana diag apply-fixes examples/e7/suggest_effects_demo.liy --json
```

`required_capabilities` names what the function uses without a value for it. A function on an open file has `fs` in `required_effects` only.

After apply mode, rerun `liyana suggest-effects ...`; `suggestions` should be empty for fixed functions.
