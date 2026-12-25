# Effect System (MVP)

Functions are pure by default.

Effect set syntax:

```aic fragment
fn f() -> () effects { io, fs } { ... }
```

A function that declares effects must also declare the matching capabilities (rule `E2009`), as shown next. The control effects `panic` and `diverge` are the exception: they need no capability. The body `...` stands for any code.

Capability authority syntax:

```aic
fn f() -> () effects { io, fs } capabilities { io, fs } { () }
```

Rules:

- Callee effects must be subset of caller declared effects.
- Async callees follow the same rule; `await` does not erase effect obligations.
- Result propagation `?` preserves the effects of its operand expression.
- Standard effect set: `io`, `fs`, `net`, `time`, `rand`, `env`, `proc`, `concurrency`, and the control effects `panic` and `diverge` ([Effects reference](reference/effects.md#panic-and-divergence)).
- A program can declare effects of its own: `effect db;` ([Declared effects](reference/effects.md#declared-effects)). Every rule here treats them like those of the language.
- The effects of a function value are in its type, `Fn(Int) -> Int effects { io }`, and count where the value is called. A function with an effect variable, `[T, effect E]`, has the effects of the functions that it gets ([Effects in function types](reference/effects.md#effects-in-function-types)).
- Capability tokens use the same names except `panic` and `diverge`, which grant no authority (`capabilities { panic }` is `E2007`).
- `total fn` declares that a function returns for every input ([Total functions](reference/effects.md#total-functions)).
- Effect declarations are canonicalized (sorted, without duplicates) during frontend loading.
- Capability declarations are canonicalized (sorted, without duplicates) during frontend loading.
- Unknown/duplicate effects are diagnostics.
- Unknown/duplicate capabilities are diagnostics.
- Interprocedural call-graph analysis computes transitive required effects.
- Pure callers that only indirectly reach effectful callees are rejected with a call-path diagnostic.
- Capability authority is enforced for declared and transitive effects with call-path provenance.
- Contracts are checked in pure mode.
- Selected resource APIs are checked for protocol safety (use-after-close / double-close).

## Resource Protocol Verification (QV-T2)

Compiler enforces stateful protocol rules for selected handles:

- `IntChannel`: valid while open for `send_int` / `recv_int`, terminal close via `close_channel`.
- `IntMutex`: valid while open for `lock_int` / `unlock_int`, terminal close via `close_mutex`.
- `Task`: terminal completion via `join_task` or `cancel_task`.
- `FileHandle`: valid while open for `file_read_line` / `file_write_str`, terminal close via `file_close`.
- TCP handle (`TcpStream`): valid while open for `tcp_send` / `tcp_recv`, terminal close via `tcp_close`.
- UDP handle (`Int`): valid while open for `udp_send_to` / `udp_recv_from`, terminal close via `udp_close`.
- Process handle (`Int`): valid while open for `is_running`, terminal transitions via `wait` or `kill`.
- Async net ops (`AsyncIntOp`/`AsyncStringOp`): terminal consumption via `async_wait_int` / `async_wait_string`.

Violation model:

- calling an API after terminal close/consume is rejected at compile time
- repeated terminal calls are rejected at compile time
- branch-local analysis is conservative to avoid false positives on mixed control-flow paths

Diagnostics:

- `E2001`: a call or loop needs an effect the function does not declare.
- `E2002`: an effectful call inside a contract, or a contract that changes a value.
- `E2003`: unknown effect.
- `E2004`: duplicate effect declaration.
- `E2005`: transitive effect path requires undeclared effect.
- `E2006`: resource protocol violation (operation on closed/consumed handle).
- `E2007`: unknown capability.
- `E2008`: duplicate capability declaration.
- `E2009`: missing capability authority for declared/transitive effects.
- `E2010`: `extern` declaration without an `effects { ... }` clause (callers inherit extern effects; see `docs/reference/effects.md`).
- `E2012`..`E2015`: a `total fn` breaks a totality rule (see `docs/reference/effects.md`).
- `E2016`..`E2020`: effects in function types and effect variables (see `docs/reference/effects.md`).
- `E2021`..`E2024`: a wrong `effect` declaration, a name of the language, an effect that callers cannot name, and one that no function has.

Examples:

- Valid capability+protocol usage: `examples/verify/capability_protocol_ok.aic`
- Invalid capability usage: `examples/verify/capability_missing_invalid.aic`
- Invalid protocol usage: `examples/verify/file_protocol_invalid.aic`
- Effects in function types: `examples/core/effect_polymorphism.aic` (valid) and `examples/core/effect_polymorphism_invalid.aic` (the errors)
- Extern effects: `examples/core/extern_effects.aic` (valid) and `examples/core/extern_effects_pure_caller_invalid.aic` (`E2001`)
