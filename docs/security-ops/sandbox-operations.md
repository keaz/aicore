# Sandbox Operations

*For users of AICore.*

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

The runtime reads the policy from the variables `LIYANA_SANDBOX_*` one time, before `main` starts. When the policy denies something, nobody inside the program can change these variables:

- `env.set` and `env.remove` return `PermissionDenied` for each name that begins with `LIYANA_SANDBOX_`.
- Each function of `std.proc` that takes `RunOptions`, such as `run_with` and `run_program_with`, returns `PermissionDenied` when `env` has such a name. So an AICore program that this program starts has the same limits.

The same is true for `LIYANA_TEST_NO_REAL_IO` in `liyana test`. To let tests use real files, sockets and processes, set the variable outside: `LIYANA_TEST_NO_REAL_IO=0 liyana test`.

## C Code Is Refused

The runtime of AICore checks the permissions, and C code calls the system without it. So `liyana run` does not start a program with C code when the policy denies something. It stops with `E5041` and exit code 1. C code is:

- a function with `extern "C"` in the program or in one of its packages, also when nobody calls it
- an entry in `[native]` of `liyana.toml`, because a library or an object file can run code before `main`

With a policy that denies nothing, such as `profiles/dev.json`, such a program runs. The example is `examples/ops/sandbox_profiles/c_code_refused.liy`.

## What the Sandbox Does Not Stop

The checks are inside the program. The operating system does not know the permissions. It enforces only `limits`, and only on Linux.

- **Other programs.** With `proc`, the program can start a shell or a program such as `rm` or `curl`, and they know no policy. Set `proc` to `false` for code that you do not trust.
- **A program that `liyana build` made.** Only `liyana run` looks for C code. A program that you start yourself with `LIYANA_SANDBOX_*` variables has the checks of the runtime and nothing more.

A project cannot get around the checks with a module of its own in `std`. The private parts of `std` can reach any address in memory, so only the standard library of the compiler has them. A module `std.*` in a folder of the project, or of a package, is the error `E1314`. The variable `LIYANA_STD_ROOT` chooses another standard library: set it only to a folder that you trust.

For hostile code, use a container or a virtual machine too.

## Example Commands

```bash
liyana run examples/ops/sandbox_profiles/fs_blocked_demo.liy --sandbox-config examples/ops/sandbox_profiles/profiles/strict.json
liyana run examples/ops/sandbox_profiles/net_blocked_demo.liy --sandbox-config examples/ops/sandbox_profiles/profiles/strict.json
liyana run examples/ops/sandbox_profiles/proc_blocked_demo.liy --sandbox-config examples/ops/sandbox_profiles/profiles/strict.json
liyana run examples/ops/sandbox_profiles/time_blocked_demo.liy --sandbox-config examples/ops/sandbox_profiles/profiles/strict.json
```

## Operational Guidance

- use `none` only for trusted local development
- use `ci` for regular automation and deterministic checks
- use `strict` for unknown samples and agent-supplied code
- always set `LIYANA_TRACE_ID` during incident investigations for correlation with telemetry
