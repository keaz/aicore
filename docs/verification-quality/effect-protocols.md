# Effect Protocol Verification

This runbook documents the effect rules and the check that no handle is used after its end. The ownership check (`src/ownership.rs`, `src/ownership/used_up.rs`) does the second part.

## Effect Rules

- Functions are pure by default.
- Declared effects must include all direct and transitive callee effects.
- Declared capabilities must authorize all declared/transitive effects.
- Unknown/duplicate effects are rejected.
- Unknown/duplicate capabilities are rejected.
- Using a handle after a call that closed, joined or consumed it is `E1277`.

## The End Of A Handle

| Type | Kind | Calls that end it |
|---|---|---|
| `IntChannel` | one owner | `close_channel` |
| `IntMutex` | one owner | `close_mutex` |
| `FileHandle` | one owner | `file_close` |
| `TcpStream`, `UdpSocket`, `TlsStream` | one owner | `tcp_close`, `udp_close`, `tls_close` |
| `ProcHandle` | one owner | `wait`, `kill` |
| `Sender[T]` | shared | `close_sender` |
| `Receiver[T]` | shared | `close_receiver` |
| `Task[T]` | shared | `join`, `join_value`, `join_task`, `cancel_task` |

A value with one owner moves into the call. A shared value stays valid in its copies, so the call only uses up the variable that it gets: `let other = tx; close_sender(tx); send(other, 1)` is allowed and returns `Closed`. A name in a pattern is a copy too.

`timeout_task`, `async_wait_int` and `async_wait_string` use nothing up, because they can run again after `Timeout`. `cancel_value_task` uses nothing up either: a join afterwards waits for the end of the task.

Invalid:

- any use of the variable after the call
- the same call a second time

Control flow:

- A function that passes its parameter to one of these calls uses the argument of its caller up too.
- A call in one branch counts after the branches, and a call in a loop counts for the next iteration.
- Assigning a new value makes the variable usable again.
- For a value in a struct (`close_sender(w.tx)`) only this part is gone.
- An element of a `Vec` (`join(tasks[i])`) is not checked, because the check does not know the index.

## Valid and Invalid Examples

Valid transitions:

```bash
aic check examples/verify/file_protocol.aic --json
aic check examples/verify/generic_channel_protocol_ok.aic --json
aic check examples/verify/used_up_values.aic --json
aic check examples/verify/capability_protocol_ok.aic --json
```

Invalid transitions (`E1277`, `E2009`):

```bash
aic check examples/verify/file_protocol_invalid.aic --json
aic check examples/verify/generic_channel_protocol_invalid.aic --json
aic check examples/verify/net_proc_protocol_invalid.aic --json
aic check examples/verify/used_up_values_invalid.aic --json
aic check examples/verify/capability_missing_invalid.aic --json
```

## Verifier-Friendly Pattern

Use single-owner handle flow:

1. allocate/acquire handle
2. perform all other operations
3. end it exactly once
4. do not use the variable afterwards
