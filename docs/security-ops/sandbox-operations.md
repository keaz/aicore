# Sandbox Operations

This runbook documents sandbox profile design, enforcement semantics, and policy usage.

## Profile Model

Built-in profiles:

- `none`: no additional restrictions
- `ci`: bounded resources, conservative permissions
- `strict`: tighter limits for untrusted workloads

Custom policy files:

- schema: `profile`, `permissions`, optional `limits`
- examples: `examples/ops/sandbox_profiles/profiles/*.json`

## Enforcement Semantics

Runtime checks map operations to domains:

- `fs`
- `net`
- `proc`
- `time`
- `env`: only a change of the sandbox itself, see below

Disallowed operations emit machine-readable JSON on stderr:

```json
{"code":"sandbox_policy_violation","trace_id":"ops-trace-001","profile":"strict","domain":"fs","operation":"read_text"}
```

The runtime reads the policy from the variables `AIC_SANDBOX_*` one time, before `main` starts. When the policy denies something, nobody inside the program can change these variables:

- `env.set` and `env.remove` return `PermissionDenied` for each name that begins with `AIC_SANDBOX_`.
- Each function of `std.proc` that takes `RunOptions`, such as `run_with` and `run_program_with`, returns `PermissionDenied` when `env` has such a name. So an AICore program that this program starts has the same limits.

The same is true for `AIC_TEST_NO_REAL_IO` in `aic test`. To let tests use real files, sockets and processes, set the variable outside: `AIC_TEST_NO_REAL_IO=0 aic test`.

## What the Sandbox Does Not Stop

The runtime of AICore makes these checks inside the program. The operating system does not know the permissions. It enforces only `limits`, and only on Linux.

- **C functions.** `unsafe { unlink(path) }` with an `extern "C"` function deletes a file also when `fs` is `false`. Look for `extern "C"` before you run code that you do not trust.
- **Other programs.** With `proc`, the program can start a shell or a program such as `rm` or `curl`, and they know no policy. Set `proc` to `false` for code that you do not trust.

For hostile code, use a container or a virtual machine too.

## Example Commands

```bash
aic run examples/ops/sandbox_profiles/fs_blocked_demo.aic --sandbox-config examples/ops/sandbox_profiles/profiles/strict.json
aic run examples/ops/sandbox_profiles/net_blocked_demo.aic --sandbox-config examples/ops/sandbox_profiles/profiles/strict.json
aic run examples/ops/sandbox_profiles/proc_blocked_demo.aic --sandbox-config examples/ops/sandbox_profiles/profiles/strict.json
aic run examples/ops/sandbox_profiles/time_blocked_demo.aic --sandbox-config examples/ops/sandbox_profiles/profiles/strict.json
```

## Operational Guidance

- use `none` only for trusted local development
- use `ci` for regular automation and deterministic checks
- use `strict` for unknown samples and agent-supplied code, after a search for `extern "C"`
- always set `AIC_TRACE_ID` during incident investigations for correlation with telemetry
