# Effect System (MVP)

Functions are pure by default.

Effect set syntax:

```aic fragment
fn f() -> () effects { io, fs } { ... }
```

The body `...` stands for any code.

The clause `capabilities { fs }` after it says that the function can use every file. A function that works only on values it gets, such as an open file, has the effect `fs` and no such clause ([Capabilities](reference/effects.md#capabilities)):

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
- Capabilities have the names of the effects, without `panic` and `diverge` (`capabilities { panic }` is `E2007`).
- `total fn` declares that a function returns for every input ([Total functions](reference/effects.md#total-functions)).
- Effect declarations are canonicalized (sorted, without duplicates) during frontend loading.
- Capability declarations are canonicalized (sorted, without duplicates) during frontend loading.
- Unknown/duplicate effects are diagnostics.
- Unknown/duplicate capabilities are diagnostics.
- Interprocedural call-graph analysis computes transitive required effects.
- Pure callers that only indirectly reach effectful callees are rejected with a call-path diagnostic.
- A function needs a capability when it uses a function that has it (`E2009`, with the call path). This includes methods, closures that it writes, names of functions as values, and `drop` methods.
- A clause that is too large is valid, and `aic check --warn-unused` reports it (`E2030`).
- Contracts are checked in pure mode.
- A handle that a call closed, joined or consumed cannot be used again (`E1277`).

## Resource Protocol Verification (QV-T2)

A call that closes, joins or consumes a handle is the last use of it. The ownership check enforces this for every function, not for a list of names:

- `IntChannel`, `IntMutex`, `FileHandle`, `TcpStream`, `UdpSocket`, `TlsStream` and `ProcHandle` have one owner. `close_channel`, `file_close`, `wait` and the other closing functions take them over.
- `Sender`, `Receiver` and `Task` are shared. `close_sender`, `close_receiver`, `join`, `join_value`, `join_task` and `cancel_task` use up the variable that they get. A copy made before stays valid and gets an `Err` at run time.
- `timeout_task`, `async_wait_int` and `async_wait_string` use nothing up, because they can run again after `Timeout`.

Violation model:

- using a handle after such a call is `E1277`, also through a helper function, in a loop, and when only one branch has the call
- closing or joining a second time is the same error

Diagnostics:

- `E2001`: a call or loop needs an effect the function does not declare.
- `E2002`: an effectful call inside a contract, or a contract that changes a value.
- `E2003`: unknown effect.
- `E2004`: duplicate effect declaration.
- `E2005`: transitive effect path requires undeclared effect.
- `E1277`: use of a handle after a call that closed, joined or consumed it.
- `E2007`: unknown capability.
- `E2008`: duplicate capability declaration.
- `E2009`: a function uses one with a capability that it does not have itself.
- `E2010`: `extern` declaration without an `effects { ... }` clause (callers inherit extern effects; see `docs/reference/effects.md`).
- `E2012`..`E2015`: a `total fn` breaks a totality rule (see `docs/reference/effects.md`).
- `E2016`..`E2020`: effects in function types, effect variables, and the effects of `drop` methods that a `dyn` value would hide (see `docs/reference/effects.md`).
- `E2030`: a `capabilities` clause names more than the function needs (`--warn-unused`).
- `E2021`..`E2024`: a wrong `effect` declaration, a name of the language, an effect that callers cannot name, and one that no function has.

Examples:

- Valid capability+protocol usage: `examples/verify/capability_protocol_ok.aic`
- Invalid capability usage: `examples/verify/capability_missing_invalid.aic`
- What the clause says: `examples/core/capability_clause.aic` (valid) and `examples/core/capability_clause_invalid.aic` (the errors)
- Invalid protocol usage: `examples/verify/file_protocol_invalid.aic`
- Effects in function types: `examples/core/effect_polymorphism.aic` (valid) and `examples/core/effect_polymorphism_invalid.aic` (the errors)
- Effects of `drop` methods: `examples/core/drop_effects.aic` (valid) and `examples/core/drop_effects_invalid.aic` (the errors)
- Extern effects: `examples/core/extern_effects.aic` (valid) and `examples/core/extern_effects_pure_caller_invalid.aic` (`E2001`)
