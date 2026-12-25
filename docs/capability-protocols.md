# Capability-Safe Effects And Resource Protocols

This guide defines capability authority for effects and the protocol checker behavior for lifecycle-sensitive resources.

## Capability Tokens

The capability tokens of the language:

- `io`
- `fs`
- `net`
- `time`
- `rand`
- `env`
- `proc`
- `concurrency`

Each effect that a program declares (`effect db;`) is a capability token too: see [Declared effects](reference/effects.md#declared-effects).

Use them in function signatures:

```aic
fn run() -> Int effects { fs, net } capabilities { fs, net } {
    0
}
```

## Signature Threading Rules

- Effects declare which side effects a function may perform.
- Capabilities declare authority to perform those effects.
- Capability requirements are enforced for direct and transitive call paths.
- Missing capability authority emits `E2009` with deterministic call-path provenance.
- `aic diag apply-fixes` provides deterministic capability insertion/upgrade fixes.

## Async, Higher-Order, And Modules

- `async fn` follows the same effect+capability authority rules.
- `await` does not erase capability obligations.
- Higher-order calls rely on the called function signature and resolved call graph.
- Module boundaries preserve the same authority contract: callers must thread required capabilities explicitly.

## Migration From Declaration-Only Effects

1. Keep existing `effects { ... }` clauses.
2. Add matching `capabilities { ... }` clauses.
3. Run `aic suggest-effects` to find missing transitive authority.
4. Run `aic diag apply-fixes --json` for deterministic one-pass remediation.

## Resource Protocol Diagnostics

A handle that a call closed, joined or consumed is gone. Using its variable afterwards is `E1277`, also when the call is in a helper, in one branch or in the head of a `match`. The error shows the call that used the value up.

- One owner, so the value moves into the call: `IntChannel` (`close_channel`), `IntMutex` (`close_mutex`), `FileHandle` (`file_close`), `TcpStream`, `UdpSocket` and `TlsStream` (`tcp_close`, `udp_close`, `tls_close`), `ProcHandle` (`wait`, `kill`).
- Shared, so only the variable is used up: `Sender[T]` (`close_sender`), `Receiver[T]` (`close_receiver`), `Task[T]` (`join`, `join_value`, `join_task`, `cancel_task`). A copy made before stays valid and gets `Closed` or `NotFound` at run time.

See [Ownership of resource handles](reference/memory.md#ownership-of-resource-handles).

A type of your program can have a protocol of its own: `#[must_end(commit, rollback)]` before a struct or enum names the methods that end a value. A use afterwards is `E1277`, and a value that a path forgets is `E2025`. With a type parameter for the state (`Conn[Open]`), a method of another state is `E1214`. See [Values that must be ended](reference/memory.md#values-that-must-be-ended) and [States of a value](reference/memory.md#states-of-a-value).

Diagnostic catalog references:

- `docs/diagnostic-codes.md`
- `docs/errors/catalog.md`

## Executable Examples

- `examples/verify/capability_protocol_ok.aic`
- `examples/verify/capability_missing_invalid.aic`
- `examples/verify/fs_protocol_ok.aic`
- `examples/verify/fs_protocol_invalid.aic`
- `examples/verify/net_proc_protocol_ok.aic`
- `examples/verify/net_proc_protocol_invalid.aic`
- `examples/verify/must_end.aic`
- `examples/verify/must_end_invalid.aic`
- `examples/verify/conn_states.aic`
- `examples/verify/conn_states_invalid.aic`
- `examples/verify/conn_protocol_invalid.aic`

## One-Pass Agent Remediation

Use this deterministic loop:

1. `aic check <file> --json`
2. `aic suggest-effects <file>`
3. `aic diag apply-fixes <file> --json`
4. `aic check <file> --json`

## Docs Test

<!-- docs-test:start -->
aic check examples/verify/capability_protocol_ok.aic --json
! aic check examples/verify/capability_missing_invalid.aic --json
aic check examples/verify/fs_protocol_ok.aic --json
! aic check examples/verify/fs_protocol_invalid.aic --json
aic check examples/verify/net_proc_protocol_ok.aic --json
! aic check examples/verify/net_proc_protocol_invalid.aic --json
! aic suggest-effects examples/e7/suggest_effects_demo.aic
aic diag apply-fixes examples/e7/suggest_effects_demo.aic --dry-run --json
<!-- docs-test:end -->
