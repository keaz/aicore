# Effect Protocol Verification

*For contributors to the compiler.*

This runbook documents the effect rules and the check that no handle is used after its end. The ownership check (`src/ownership.rs`, `src/ownership/used_up.rs`) does the second part.

## Effect Rules

- Functions are pure by default.
- Declared effects must include all direct and transitive callee effects.
- A function that uses one with a capability needs the capability too ([Capabilities](../reference/effects.md#capabilities)).
- Unknown/duplicate effects are rejected.
- Unknown/duplicate capabilities are rejected.
- Using a handle after a call that closed, joined or consumed it is `E1277`.

## The End Of A Handle

| Type | Kind | Calls that end it |
|---|---|---|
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

## Protocols Of A Program

`#[must_end(commit, rollback)]` before a struct or enum gives a type of the program such a protocol, and one rule more: the program *has to* call one of the methods. `src/typecheck/must_end.rs` checks the list, and `src/ownership/must_end.rs` follows the values.

| Error | Meaning |
|---|---|
| `E1277` | a use after one of the listed methods ended the value |
| `E2025` | a path that loses the value: the end of a scope, `return`, `?`, `break`, `continue`, a new value in its place |
| `E2026` | the value goes to a place where nobody can check its end |
| `E2027` | the list or its place is wrong, or no listed method ends a value for good |
| `E1214` | a method of another state: `c.send(1)` for a `Conn[Closed]`, when `send` is in `impl Conn[Open]` |

A handle of `std` has no such duty, because its owner closes it at the end of the scope. A panic calls none of the listed methods. [Values that must be ended](../reference/memory.md#values-that-must-be-ended) has all rules, and [States of a value](../reference/memory.md#states-of-a-value) shows a connection with states.

## Valid and Invalid Examples

Valid transitions:

```bash
liyana check examples/verify/file_protocol.liy --json
liyana check examples/verify/generic_channel_protocol_ok.liy --json
liyana check examples/verify/used_up_values.liy --json
liyana check examples/verify/must_end.liy --json
liyana check examples/verify/conn_states.liy --json
liyana check examples/verify/capability_protocol_ok.liy --json
```

Invalid transitions (`E1214`, `E1277`, `E2009`, `E2025`-`E2027`):

```bash
liyana check examples/verify/file_protocol_invalid.liy --json
liyana check examples/verify/generic_channel_protocol_invalid.liy --json
liyana check examples/verify/net_proc_protocol_invalid.liy --json
liyana check examples/verify/used_up_values_invalid.liy --json
liyana check examples/verify/must_end_invalid.liy --json
liyana check examples/verify/must_end_list_invalid.liy --json
liyana check examples/verify/conn_states_invalid.liy --json
liyana check examples/verify/conn_protocol_invalid.liy --json
liyana check examples/verify/capability_missing_invalid.liy --json
```

## Verifier-Friendly Pattern

Use single-owner handle flow:

1. allocate/acquire handle
2. perform all other operations
3. end it exactly once
4. do not use the variable afterwards
