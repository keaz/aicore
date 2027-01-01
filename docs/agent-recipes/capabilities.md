# Capability-Safe Effects And Resource Protocols

*For AI agents that write Liyana programs.*

This guide says when a function needs a `capabilities` clause, and how the compiler checks the end of handles. The rules are in [Capabilities](../reference/effects.md#capabilities).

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

Each effect that a program declares (`effect db;`) is a capability token too: see [Declared effects](../reference/effects.md#declared-effects).

Use them in function signatures:

```liyana
fn run() -> Int effects { fs, net } capabilities { fs, net } {
    0
}
```

## Who needs the clause

- `effects { fs }` says that a function uses files. `capabilities { fs }` says that it can use every file.
- A function needs a capability when it uses a function that has it. A missing one is `E2009`, with the call path.
- A function that works only on values it gets needs none: `fs.file_read_line(file)` and `net.tcp_stream_send(stream, data)` have no clause.
- A method of an `impl` cannot have a capability that its trait does not have (`E1108`).
- `liyana diag apply-fixes` writes missing clauses, and with `--warn-unused` it makes the ones smaller that are too large (`E2030`).

## Async, Higher-Order, And Modules

- `async fn` follows the same rules, and `await` changes nothing.
- The function that writes a closure, or the name of a function as a value, needs the capability. The one that calls the value needs only the effects.
- The rules are the same over modules and packages.

## Old Programs

Before #497 a function needed a capability for each of its effects, and a method needed none.

1. Run `liyana diag apply-fixes <file> --json`. It adds the clauses of methods, also in the trait.
2. Run it again with `--warn-unused` to remove what a function does not need.

## Resource Protocol Diagnostics

A handle that a call closed, joined or consumed is gone. Using its variable afterwards is `E1277`, also when the call is in a helper, in one branch or in the head of a `match`. The error shows the call that used the value up.

- One owner, so the value moves into the call: `IntMutex` (`close_mutex`), `FileHandle` (`file_close`), `TcpStream`, `UdpSocket` and `TlsStream` (`tcp_close`, `udp_close`, `tls_close`), `ProcHandle` (`wait`, `kill`).
- Shared, so only the variable is used up: `Sender[T]` (`close_sender`), `Receiver[T]` (`close_receiver`), `Task[T]` (`join`, `join_value`, `join_task`, `cancel_task`). A copy made before stays valid and gets `Closed` or `NotFound` at run time.

See [Ownership of resource handles](../reference/memory.md#ownership-of-resource-handles).

A type of your program can have a protocol of its own: `#[must_end(commit, rollback)]` before a struct or enum names the methods that end a value. A use afterwards is `E1277`, and a value that a path forgets is `E2025`. With a type parameter for the state (`Conn[Open]`), a method of another state is `E1214`. See [Values that must be ended](../reference/memory.md#values-that-must-be-ended) and [States of a value](../reference/memory.md#states-of-a-value).

Diagnostic catalog references:

- `docs/diagnostic-codes.md`
- `docs/errors/catalog.md`

## Executable Examples

- `examples/verify/capability_protocol_ok.liy`
- `examples/verify/capability_missing_invalid.liy`
- `examples/core/capability_clause.liy`
- `examples/core/capability_clause_invalid.liy`
- `examples/io/scoped_directory.liy`
- `examples/io/scoped_directory_invalid.liy`
- `examples/verify/fs_protocol_ok.liy`
- `examples/verify/fs_protocol_invalid.liy`
- `examples/verify/net_proc_protocol_ok.liy`
- `examples/verify/net_proc_protocol_invalid.liy`
- `examples/verify/must_end.liy`
- `examples/verify/must_end_invalid.liy`
- `examples/verify/conn_states.liy`
- `examples/verify/conn_states_invalid.liy`
- `examples/verify/conn_protocol_invalid.liy`

## One-Pass Agent Remediation

Use this deterministic loop:

1. `liyana check <file> --json`
2. `liyana suggest-effects <file>`
3. `liyana diag apply-fixes <file> --json`
4. `liyana check <file> --json`

## Docs Test

<!-- docs-test:start -->
liyana check examples/verify/capability_protocol_ok.liy --json
! liyana check examples/verify/capability_missing_invalid.liy --json
liyana check examples/core/capability_clause.liy --json
! liyana check examples/core/capability_clause_invalid.liy --json
liyana check examples/verify/fs_protocol_ok.liy --json
! liyana check examples/verify/fs_protocol_invalid.liy --json
liyana check examples/verify/net_proc_protocol_ok.liy --json
! liyana check examples/verify/net_proc_protocol_invalid.liy --json
! liyana suggest-effects examples/e7/suggest_effects_demo.liy
liyana diag apply-fixes examples/e7/suggest_effects_demo.liy --dry-run --json
<!-- docs-test:end -->
