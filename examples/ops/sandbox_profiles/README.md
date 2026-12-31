# Sandbox Profiles Examples

This directory demonstrates `OPS-T2` sandbox policy behavior.

## Profile Files

- `profiles/dev.json`: unrestricted development profile
- `profiles/ci.json`: CI profile (resource limits + no net/proc)
- `profiles/prod.json`: production profile (resource limits + no net/proc)
- `profiles/strict.json`: fully locked-down profile

## Runtime Policy Demos

- `fs_blocked_demo.liy`
- `net_blocked_demo.liy`
- `proc_blocked_demo.liy`
- `time_blocked_demo.liy`
- `c_code_refused.liy`: a program with a C function. With a policy that denies something, `liyana run` stops with `E5041` and does not start it

Run with a policy file:

```bash
liyana run examples/ops/sandbox_profiles/fs_blocked_demo.liy \
  --sandbox-config examples/ops/sandbox_profiles/profiles/strict.json
```

When a disallowed operation is invoked, runtime emits machine-readable diagnostics on stderr:

```json
{"code":"sandbox_policy_violation","trace_id":"ops-trace-001","profile":"strict","domain":"fs","operation":"read_text"}
```
