# IO Runtime Lifecycle And Service Playbook

*For users of Liyana.*

This document provides agent-focused lifecycle rules, capability boundaries, and long-running service constraints.

## Resource Lifecycle Rules

### Filesystem

- Use `temp_file`/`temp_dir` for scratch paths.
- Prefer `move` over copy+delete for finalization.
- Treat `delete` as best-effort cleanup with explicit error matching.

### Processes

- `spawn` returns the owner of the process. `wait` returns the exit status and `kill` stops the process; both take the handle over.
- A `ProcHandle` that goes away without them lets the process run on, and the runtime collects its exit status later.
- Prefer `run`/`pipe` for short-lived commands with captured output.

### Networking

- Sockets and listeners close with their owner, in reverse order. Use `tcp_close`/`udp_close` to close one early.
- To stop a task that waits in `tcp_accept` or `tcp_recv`, close the socket: the task gets `ConnectionClosed`.
- Use explicit receive/send timeout values to prevent unbounded blocking.

### Concurrency

- Join every task whose work must be done before the program ends. Other tasks need no join: they release everything at their end.
- Channels and locks close with their last copy.
- The tables of files, sockets, processes, channels and locks grow as needed. The limits of the system still count, for example the number of open files.
- `send` waits while the channel is full, so a fast sender waits for the receiver.
- Use `try_send` / `try_recv` when the caller must stay non-blocking, and `recv_timeout` for a wait with a limit.
- `select2` waits for two channels and `select_any` for any number; use them instead of ad-hoc busy loops.

## Capability Boundaries For Agents

- Keep effectful IO in orchestration functions.
- Keep domain logic pure where possible.
- Use wrapper functions that convert runtime enums to app-specific policy decisions.

## Failure-Handling Templates

### Template: process fallback

```liyana
import std.proc;
import std.vec;

fn run_or_fallback() -> ProcResult effects { proc, env } capabilities { proc, env } {
    match run_program("cmd", []) {
        Ok(out) => out,
        Err(_) => ProcResult { status: 1, stdout: "", stderr: "" },
    }
}
```

### Template: network timeout policy

```liyana
import std.bytes;
import std.net;

fn recv_or_empty(conn: TcpStream) -> Bytes effects { net } capabilities { net } {
    match tcp_recv(conn, 4096, 1000) {
        Ok(payload) => payload,
        Err(err) => match err {
            Timeout => Bytes { data: "" },
            _ => Bytes { data: "" },
        },
    }
}
```

### Template: cooperative task cancellation

```liyana
import std.concurrent;

fn stop_task(task: Task[Int]) -> Bool effects { concurrency } capabilities { concurrency } {
    match cancel_task(task) {
        Ok(done) => done,
        Err(_) => false,
    }
}
```

`cancel_task` uses the task up. Joining the same variable afterwards is `E1277`:

```liyana error=E1277
import std.concurrent;

fn stop_and_join(task: Task[Int]) -> () effects { concurrency } capabilities { concurrency } {
    let _cancelled = cancel_task(task);
    let _joined = join_task(task);
    ()
}
```

To wait until a cancelled task has ended, make a copy first and join the copy. The join returns `Cancelled`:

```liyana
import std.concurrent;

fn stop_and_wait(task: Task[Int]) -> () effects { concurrency } capabilities { concurrency } {
    let ends = task;
    let _cancelled = cancel_task(task);
    let _joined = join_task(ends);
    ()
}
```

## Performance Constraints (Current Runtime)

- Handle tables are bounded in runtime implementation:
  - process handles: 64
  - network handles: 128
  - task handles: 128
  - channel handles: 128
  - mutex handles: 128
- The capacity of a channel is bounded and validated.
- Runtime uses blocking host primitives; avoid creating unbounded numbers of threads or open descriptors.
- Channel select uses short timed polling under the hood; prefer bounded `timeout_ms` and avoid unbounded service loops without cancellation.

## Safety Constraints

- No null in source-level API surface.
- All fallible operations are typed (`Result[_, ErrorEnum]`), forcing explicit failure handling.
- Avoid panic-based control flow in service loops; reserve panic for irrecoverable paths. A server that runs the work for each request in `panic.catch` goes on after a request that panics.

## Docs-To-Implementation Dry Run

Use these examples as canonical templates:

- CLI app baseline: `examples/io/cli_file_pipeline.liy`
- TCP loopback service: `examples/io/tcp_echo.liy`
- Worker orchestration: `examples/io/worker_pool.liy`

Each is included in CI examples-check/examples-run gates.
