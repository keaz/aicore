# IO Runtime Error Model And Remediation

*For users of Liyana.*

This document maps compile-time diagnostics and runtime errors to practical remediation actions for agents.

## Compile-Time Diagnostics (Structured)

Use `liyana check --json` for machine-readable diagnostics.

| Code | Meaning | Typical cause | Suggested remediation |
|---|---|---|---|
| `E1277` | use after the end of a handle | operation on a handle after a call that closed, joined or consumed it | reorder lifecycle calls or allocate a fresh handle before reuse |
| `E2001` | undeclared effect usage | called effectful API from function missing `effects { ... }` | add required effects on the enclosing function |
| `E2003` | unknown effect declaration | typo in effect name | use an effect of the language (`io, fs, net, time, rand, env, proc, concurrency`), or declare it: `effect db;` |
| `E2004` | duplicate effect declaration | same effect listed twice | remove duplicates; canonical order is auto-normalized |
| `E2005` | transitive effect path missing | indirect calls reach effectful leaf | add effect on top-level caller or split pure/effectful paths |
| `E2007` | unknown capability declaration | typo in capability name | use known taxonomy: `io, fs, net, time, rand, env, proc, concurrency` |
| `E2008` | duplicate capability declaration | same capability listed twice | remove duplicates; canonical order is auto-normalized |
| `E2009` | missing capability | the function uses one with a path, an address or a command, and has no clause for it | add `capabilities { ... }`, or take an open value such as a `FileHandle` |
| `E2100` | missing imported module | module not available/imported | add valid `import` and ensure module exists |
| `E2102` | symbol requires explicit import | symbol reachable only through module import | add explicit `import module.path;` |

Historical compatibility note:

- `E6007` is retained as a registered historical code for older tooling/docs compatibility, but current Windows-target builds no longer emit it after the shared Windows proc/net/concurrency runtime landed.

## Runtime Error Enums

### `FsError`

- `NotFound`: path missing
- `PermissionDenied`: ACL/ownership violation
- `AlreadyExists`: destination collision
- `InvalidInput`: invalid path/arguments
- `Io`: other host IO failures

Remediation:

- validate paths with `exists` and `metadata`
- create unique temp names for writes/copies
- retry only on transient `Io`; fail fast on `InvalidInput`

### `EnvError`

- `NotFound`, `PermissionDenied`, `InvalidInput`, `Io`

Remediation:

- branch on missing optional variables vs required ones
- avoid mutating process env in pure library code; keep env access at app boundary

### `ProcError`

- `NotFound`, `PermissionDenied`, `InvalidInput`, `Io`, `UnknownProcess`

Remediation:

- validate command strings before spawn/run
- always `wait` spawned handles
- treat `UnknownProcess` as idempotent cleanup case for kill/wait flows

### `NetError`

- `NotFound`, `PermissionDenied`, `Refused`, `Timeout`, `AddressInUse`, `InvalidInput`, `Io`

Remediation:

- retry with backoff for `Timeout`/`Refused`
- rotate address/port for `AddressInUse`
- fail fast for `InvalidInput`

### `ConcurrencyError`

- `NotFound`, `Timeout`, `Cancelled`, `InvalidInput`, `Panic`, `Closed`, `Io`

Remediation:

- treat `Cancelled` and `Closed` as expected control flow outcomes
- reserve retries for `Timeout`/transient `Io`
- treat `Panic` as task failure boundary and isolate/restart worker units
- `Panic` from `lock`, `read_lock` or `write_lock` means that a panic ended a guard of this lock: check or replace the value after `clear_panic` or `clear_rwlock_panic`

## Retry/Backoff Pattern

Use deterministic jittered retries with `std.time` + `std.rand`.

```liyana
import std.time;
import std.rand;

fn next_delay(base: Int, attempt: Int) -> Int effects { rand } capabilities { rand } {
    let jitter = random_range(0, 5);
    base + attempt * 5 + jitter
}

fn wait_retry(base: Int, attempt: Int) -> () effects { time, rand } capabilities { time, rand } {
    sleep_ms(next_delay(base, attempt));
    ()
}
```

## Diagnostics + Runtime Correlation

- Compile-time diagnostics catch API misuse and missing effect/capability authority before execution.
- Runtime enums capture host/runtime outcomes after effects are allowed.
- Agent policy should prioritize fixing diagnostics first, then applying runtime fallback branches.

## Negative Example (CI)

- `examples/io/effect_misuse_fs.liy` intentionally triggers `E2001` to validate effect enforcement.
- `examples/verify/file_protocol_invalid.liy` intentionally triggers `E1277` for a file handle after `file_close`.
- `examples/verify/generic_channel_protocol_invalid.liy` intentionally triggers `E1277` for a sender and a receiver after their close.
- `examples/verify/capability_missing_invalid.liy` intentionally triggers `E2009` to validate capability enforcement.
- `examples/e5/panic_line_map.liy` validates runtime panic surfacing and panic-location diagnostics.
