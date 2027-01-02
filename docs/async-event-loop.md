# Async Event Loop Runtime

*For users of Liyana.*

This document defines the runtime model used by async submit/wait APIs in `std.net`, `std.tls`, and `std.fs`.

## Scope

- Single-process runtime with a configurable async worker pool (`1..=32` worker threads, default `1`).
- Bounded operation queue with deterministic backpressure.
- Reactor-based non-blocking socket progress for async TCP accept/send/recv.
- Async submit/wait API surface for TCP accept/send/recv.
- TLS async submit/wait API surface for TLS send/recv.
- Task-backed async filesystem submit/wait API surface for text/bytes file operations.

## Async Runtime Support Matrix

| Capability | Status | Evidence anchor |
|---|---|---|
| `std.net` async submit/wait/cancel/poll/wait-many/shutdown | Supported | Runtime async reactor in `src/codegen/runtime/part04.c` + execution tests `exec_net_async_event_loop_multi_connection`, `exec_net_async_wait_many_paths_are_stable`, `exec_net_async_queue_backpressure_and_shutdown` |
| `std.fs` async submit/wait/cancel/poll/wait-many/shutdown | Supported | Task-backed runtime bridge in `std/fs.liy` + `src/codegen/runtime/part03.c` + execution tests `exec_fs_async_submit_wait_roundtrip`, `exec_fs_async_runtime_backpressure_is_deterministic`, `exec_fs_async_wait_timeout_retry_is_stable` |
| `await` submit bridge for net/tls async handles | Supported | Runtime poll helpers (`aic_rt_async_poll_int`, `aic_rt_async_poll_string`) + execution test `exec_async_await_submit_bridge_drives_reactor_without_task_spawn` |
| `await` submit bridge for fs async handles | Supported | Task-join helper (`aic_rt_conc_join_value`) + execution test `exec_async_await_fs_submit_bridge_roundtrip` |
| `std.tls` async submit/wait/cancel/poll/wait-many/shutdown | Supported | OpenSSL-backed builds report slot-backed TLS async pressure, and execution tests cover timeout/cancel/poll/wait-many/shutdown/backpressure paths against a local TLS harness; a program that opens TLS connections needs OpenSSL when `liyana` compiles it, and without it `liyana build` stops with `E5040` |
| Linux/macOS runtime backend | Supported | Reactor-backed async paths are execution-tested on non-Windows targets |
| Windows async runtime backend | Supported (client-runtime scope) | Shared reactor backend in `src/codegen/runtime/part04.c` + Windows CI smoke coverage for TCP loopback plus async accept/recv wait/cancel/shutdown lifecycle (`exec_net_async_wait_negative_paths_are_stable`, `exec_net_tcp_loopback_echo`) and Windows-target build smoke in `tests/e7_build_hermetic_tests.rs` |

Windows coverage in this document is intentionally low-level: the supported substrate is the transport/runtime contract that service libraries build on.

## API Surface

`std/net.liy` now exposes:

- `async_accept_submit(listener, timeout_ms) -> Result[AsyncAcceptOp, NetError]`
- `async_wait_accept(op, timeout_ms) -> Result[TcpStream, NetError]`, and `async_cancel_accept`, `async_poll_accept`, `async_wait_many_accept` and `async_wait_any_accept`
- `async_tcp_send_submit(handle, payload) -> Result[AsyncIntOp, NetError]`
- `async_tcp_recv_submit(handle, max_bytes, timeout_ms) -> Result[AsyncStringOp, NetError]`
- `async_wait_int(op, timeout_ms) -> Result[Int, NetError]`
- `async_wait_string(op, timeout_ms) -> Result[Bytes, NetError]`
- `async_cancel_int(op) -> Result[Bool, NetError]`
- `async_cancel_string(op) -> Result[Bool, NetError]`
- `async_poll_int(op) -> Result[Option[Int], NetError]`
- `async_poll_string(op) -> Result[Option[Bytes], NetError]`
- `async_wait_many_int(ops, timeout_ms) -> Result[AsyncIntSelection, NetError]`
- `async_wait_many_string(ops, timeout_ms) -> Result[AsyncStringSelection, NetError]`
- `async_wait_any_int(op1, op2, timeout_ms) -> Result[AsyncIntSelection, NetError]`
- `async_wait_any_string(op1, op2, timeout_ms) -> Result[AsyncStringSelection, NetError]`
- `async_ready_set() -> Result[AsyncReadySet, NetError]`, `async_ready_add_accept`, `async_ready_add_int` and `async_ready_add_string`, and `async_ready_next(set, timeout_ms) -> Result[Int, NetError]`: [Thousands of connections](#thousands-of-connections)
- `async_runtime_pressure() -> Result[AsyncRuntimePressure, NetError]`
- `async_shutdown() -> Result[Bool, NetError]`
- Convenience wrappers: `async_accept`, `async_tcp_send`, `async_tcp_recv`

`std/tls.liy` now exposes:

- `tls_async_send_submit(stream, data, timeout_ms) -> Result[AsyncIntOp, TlsError]`
- `tls_async_recv_submit(stream, max_bytes, timeout_ms) -> Result[AsyncStringOp, TlsError]`
- `tls_async_wait_int(op, timeout_ms) -> Result[Int, TlsError]`
- `tls_async_wait_string(op, timeout_ms) -> Result[Bytes, TlsError]`
- `tls_async_cancel_int(op) -> Result[Bool, TlsError]`
- `tls_async_cancel_string(op) -> Result[Bool, TlsError]`
- `tls_async_poll_int(op) -> Result[Option[Int], TlsError]`
- `tls_async_poll_string(op) -> Result[Option[Bytes], TlsError]`
- `tls_async_wait_many_int(ops, timeout_ms) -> Result[TlsAsyncIntSelection, TlsError]`
- `tls_async_wait_many_string(ops, timeout_ms) -> Result[TlsAsyncStringSelection, TlsError]`
- `tls_async_wait_any_int(op1, op2, timeout_ms) -> Result[TlsAsyncIntSelection, TlsError]`
- `tls_async_wait_any_string(op1, op2, timeout_ms) -> Result[TlsAsyncStringSelection, TlsError]`
- `tls_async_runtime_pressure() -> Result[AsyncRuntimePressure, TlsError]`
- `tls_async_shutdown() -> Result[Bool, TlsError]`
- Convenience wrappers: `tls_async_send`, `tls_async_recv`

`std/fs.liy` now exposes:

- `async_read_text_submit(path) -> Result[AsyncFsTextOp, FsError]`
- `async_read_bytes_submit(path) -> Result[AsyncFsBytesOp, FsError]`
- `async_write_text_submit(path, content) -> Result[AsyncFsBoolOp, FsError]`
- `async_write_bytes_submit(path, content) -> Result[AsyncFsBoolOp, FsError]`
- `async_append_text_submit(path, content) -> Result[AsyncFsBoolOp, FsError]`
- `async_append_bytes_submit(path, content) -> Result[AsyncFsBoolOp, FsError]`
- `async_wait_text(op, timeout_ms) -> Result[String, FsError]`
- `async_wait_bytes(op, timeout_ms) -> Result[Bytes, FsError]`
- `async_wait_bool(op, timeout_ms) -> Result[Bool, FsError]`
- `async_poll_text(op) -> Result[Option[String], FsError]`
- `async_poll_bytes(op) -> Result[Option[Bytes], FsError]`
- `async_poll_bool(op) -> Result[Option[Bool], FsError]`
- `async_cancel_text(op) -> Result[Bool, FsError]`
- `async_cancel_bytes(op) -> Result[Bool, FsError]`
- `async_cancel_bool(op) -> Result[Bool, FsError]`
- `async_wait_many_text(ops, timeout_ms) -> Result[FsAsyncTextSelection, FsError]`
- `async_wait_many_bytes(ops, timeout_ms) -> Result[FsAsyncBytesSelection, FsError]`
- `async_wait_many_bool(ops, timeout_ms) -> Result[FsAsyncBoolSelection, FsError]`
- `async_wait_any_text(op1, op2, timeout_ms) -> Result[FsAsyncTextSelection, FsError]`
- `async_wait_any_bytes(op1, op2, timeout_ms) -> Result[FsAsyncBytesSelection, FsError]`
- `async_wait_any_bool(op1, op2, timeout_ms) -> Result[FsAsyncBoolSelection, FsError]`
- `async_runtime_pressure() -> Result[FsAsyncRuntimePressure, FsError]`
- `async_shutdown() -> Result[Bool, FsError]`
- Convenience wrappers: `async_read_text`, `async_read_bytes`, `async_write_text`, `async_write_bytes`, `async_append_text`, `async_append_bytes`

Language-level bridge:

- `await` now also accepts submit results directly:
  - `await Result[AsyncAcceptOp, NetError] -> Result[TcpStream, NetError]`
  - `await Result[AsyncIntOp, NetError] -> Result[Int, NetError]`
  - `await Result[AsyncStringOp, NetError] -> Result[Bytes, NetError]`
  - `await Result[AsyncIntOp, TlsError] -> Result[Int, TlsError]`
  - `await Result[AsyncStringOp, TlsError] -> Result[Bytes, TlsError]`
  - `await Result[AsyncFsBoolOp, FsError] -> Result[Bool, FsError]`
  - `await Result[AsyncFsTextOp, FsError] -> Result[String, FsError]`
  - `await Result[AsyncFsBytesOp, FsError] -> Result[Bytes, FsError]`

## Core Async Lowering Model

- `async fn` still has a distinct surface type: call sites see `Async[T]` and must consume it with `await`.
- Current codegen lowers ordinary async functions to compiler-managed future frames with:
  - an explicit `state` slot
  - persisted parameter/local storage for values that must survive suspension
  - generated poll/drop helpers attached to the `Async[T]` handle
- `await` inside `async fn` lowers to resumable suspension points:
  - ordinary `await Async[T]` polls the child future once with `aic_rt_async_poll_once`
  - pending child work returns `1` from the generated poll helper and resumes from the stored state on the next poll
  - completed child futures are dropped after their result is extracted
- The non-blocking reactor/task integration point for I/O-backed work is the submit bridge:
  - `await Result[Async*Op, NetError|TlsError]`
  - `await Result[AsyncFs*Op, FsError]`
- submit-bridge polling is delegated to one-shot runtime helpers inside the async state machine:
  - `aic_rt_net_async_poll_int_once` / `aic_rt_net_async_poll_string_once`
  - `aic_rt_tls_async_poll_int_once` / `aic_rt_tls_async_poll_string_once`
  - `aic_rt_conc_join_poll` for fs task-backed handles
- Outside an async state machine, `await Async[T]` still uses the runtime drive loop (`aic_rt_async_drive`) to poll a future to completion.

## Wrapper Semantics

- `async_accept`, `async_tcp_send`, and `async_tcp_recv` are thin wrappers over submit + wait:
  - `async_accept(listener, timeout_ms)` = `async_accept_submit(listener, timeout_ms)` then `async_wait_accept(op, timeout_ms)`
  - `async_tcp_send(handle, payload, timeout_ms)` = `async_tcp_send_submit(handle, payload)` then `async_wait_int(op, timeout_ms)`
  - `async_tcp_recv(handle, max_bytes, timeout_ms)` = `async_tcp_recv_submit(handle, max_bytes, timeout_ms)` then `async_wait_string(op, timeout_ms)`
  - When the wait times out, the wrapper cancels the operation, because the caller has no handle for it. A result that came at the last moment still counts. After a send that timed out, the peer can have a part of the data. `tls_async_send` and `tls_async_recv` do the same.
- Wrapper methods preserve submit failures exactly: submit `Err` is returned directly, with no remapping.
- An operation counts its copies, and the last copy ends it. See [Async Operations End by Themselves](io-concurrency-runtime.md#async-operations-end-by-themselves).
- Wait handles are single-consumer. Re-waiting the same completed handle returns `NetError::NotFound`.
- Timeout while waiting keeps the operation pending and releases the claim so a later wait can retry.
- TLS async wait follows the same retry model; timeout maps to `TlsError::Timeout`.
- `async_cancel_*` / `tls_async_cancel_*` are idempotent and report whether cancellation was applied via `Bool`.
- `async_poll_*` / `tls_async_poll_*` perform zero-timeout probes and return `Option` without blocking.
- Receives that wait at the same time on one stream get its data in the order in which they were submitted, over TCP and over TLS. Sends on one stream go out in that order too, each one complete.
- `async_wait_many_*` / `tls_async_wait_many_*` return the index and the result of the first operation that is over. When several are over already, it is the one with the lowest index. When an operation ended with an error, also with a timeout of its own, they return this error. A timeout of the wait itself leaves the vector ready for another call.
- `async_wait_any_*` / `tls_async_wait_any_*` remain compatibility wrappers over `wait_many_*` for two-op selection.

## Await Submit Bridge Semantics

- `await async_accept_submit(listener, timeout_ms)` lowers to runtime polling over the submit handle.
- Polling inside async state machines uses reactor-backed one-shot helpers:
  - `aic_rt_net_async_poll_int_once`
  - `aic_rt_net_async_poll_string_once`
  - `aic_rt_tls_async_poll_int_once`
  - `aic_rt_tls_async_poll_string_once`
  - `aic_rt_conc_join_poll`
- Ordinary `await` on `Async[T]` inside async state machines polls once and suspends; outside async state machines it is driven to completion by `aic_rt_async_drive`.
- Drive-loop polling still uses short wait slices and cooperative yield (`sleep_ms(1)`) between retry windows.
- Terminal timeout completion remains `Err(Timeout)` (not remapped to `NotFound`).
- Fs async wait timeout keeps the underlying task pending and releases the claim so a later wait can retry.
- Sync `std.fs` APIs still report the stable filesystem subset (`NotFound`, `PermissionDenied`, `AlreadyExists`, `InvalidInput`, `Io`); `Timeout` and `Cancelled` are reserved for async filesystem/runtime-control paths.

Example:

```liyana
import std.net;

// The result of the operation is the connection, and its new owner closes it.
async fn accept_socket(listener: TcpListener) -> Result[TcpStream, NetError] effects { net, concurrency } capabilities { net, concurrency } {
    await async_accept_submit(listener, 2000)
}
```

A connection always comes from a function of `std`, such as `tcp_connect` or an accept. There is no function that makes one out of a number (`tcp_stream(id)` is gone), so a program cannot use a socket that it inherits from the process that started it.

## Runtime Architecture

- One thread, the event loop, waits for all operations of `std.net` and `std.tls`. It starts with the first operation and sleeps while nothing happens. The number of threads does not depend on the number of connections or operations.
- `LIYANA_RT_LIMIT_NET_ASYNC_WORKERS` sets the number of event loops (default `1`, max `32`), for programs whose async traffic needs more than one core. A connection belongs to one loop, so its operations keep their order.
- An operation starts at once, in the thread that submits it. When the socket is ready already, it is over before the submit returns. Otherwise the loop registers the socket and finishes the operation when the socket gets ready.
- You can submit both a read and a write on one stream before waiting, as in the [event loop example](../examples/io/async_net_event_loop.liy).
- A descriptor number can be reused as soon as the socket closes. An event names the handle of its socket and not the descriptor, so an old event never reaches a new socket.
- A close ends the operations of the socket with `ConnectionClosed` before it returns.
- If the system refuses a poller or the registration of a socket, the loop uses `poll` for all sockets until no operation is left.
- Accepted TCP sockets are registered through the synchronized net handle table, so parallel async accept workers cannot publish duplicate or lost stream handles.
- Reactor backends:
  - Linux: `epoll`
  - macOS/BSD: `kqueue`
  - Other Unix systems and the Unix fallback use `poll`. Windows uses `select`.
- Active sockets are temporarily switched to non-blocking mode while an async op is in flight and restored when the op completes.
- Completion data is published through per-operation condition variables, and through the ready sets that have the operation.
- Cancelled operations resolve as typed cancellation errors (`NetError::Cancelled` / `TlsError::Cancelled`).
- A cancelled operation is over when the call returns, so the next pressure snapshot does not count it.
- `async_shutdown` enters drain mode:
  - new submissions are rejected with deterministic `NetError`,
  - active operations are completed/drained,
  - the thread of the event loop ends before the function returns, unless operations of `std.tls` still need it.

## Thousands of connections

For a server with many quiet connections, submit one receive for each connection and put them into an `AsyncReadySet`. `async_ready_next` sleeps until one of them is over and returns the tag that you gave it, for example the place of the connection in a list. Then take the result with a time of 0, answer, submit the next receive and add it. The set holds operations of `std.net` and `std.tls` together. The time for a result does not depend on the number of connections, because nothing looks at the quiet ones. [`examples/io/async_ready_set.liy`](../examples/io/async_ready_set.liy) is a complete echo server.

For a vector of operations, keep the same vector between calls to `async_wait_many_*` or `tls_async_wait_many_*`. Replace the finished operation at the returned index. For example, after a successful receive on a TCP stream, the [wait-many example](../examples/io/async_wait_many_orchestration.liy) does this.

```liyana
let Ok(next) = async_tcp_recv_submit(recv_server2, 64, 2000) else { return 1 };
string_ops[first.index] = next;
```

The first wait registers the operations once. Replacing a single entry updates one registration. Finding the lowest ready index takes at most logarithmic time in the size of the buffer. A new buffer, a copy made to preserve another value or a reorder such as `reverse` needs a new index. Waiting keeps no extra owners of the operations. Taking a result still consumes it, so replace or remove that operation before waiting again.

A program can have as many operations as its memory and the open files of the system allow. Measured on macOS with 10,000 connections of each kind that wait for their next bytes:

| | Memory of the process for each connection | Threads |
|---|---|---|
| TCP | 0.7 KB | 1 for all |
| TLS 1.3 | 50 KB, most of it of OpenSSL | the same one |

The numbers leave out the buffers of the system. Keeping the two vectors for `wait_many` alongside a ready set added about 64 bytes per read in this test on macOS. The test opens TCP connections on the loopback interface and runs OpenSSL over local socket pairs for TLS. Run `cargo test --test runtime_functions_tests one_thread_waits_for_twenty_thousand_connections -- --nocapture` to measure on your system.

Raise the limit for open files (`ulimit -n`) above the number of connections. To set a limit of your own, use `LIYANA_RT_LIMIT_NET_ASYNC_OPS` and `LIYANA_RT_LIMIT_TLS_ASYNC_OPS`.

## File workers

Each accepted file operation gets a worker immediately. An idle worker can take the next operation. When all workers are busy, the runtime starts another thread within the existing operation limits. Up to four idle threads wait for one second before exiting. The workers have nothing to do with the event loop of `std.net` and `std.tls`. On Windows a file worker uses the system stack size.

The six `fs.async_*_submit` calls use the file workers. Explicit calls to `fs.spawn_*` and `concurrent.spawn_named` still start individual tasks. An explicit task whose name begins with `fs.` contributes to file pressure, including when you choose the name yourself. The operation limit applies when submitting async file operations. An explicit task can raise the count above that limit.

`fs.async_shutdown` retires idle workers and rejects later file submissions with `Cancelled`. Accepted file operations finish. Wait for a write to finish before starting another if their order matters.

`tls_async_shutdown` cancels the operations of `std.tls`. A later one can start.

## Backpressure and Determinism

- Without a setting there is no fixed limit for the operations of `std.net` and `std.tls`. Above `LIYANA_RT_LIMIT_NET_ASYNC_OPS`, a submit returns `NetError::Io`, and above `LIYANA_RT_LIMIT_TLS_ASYNC_OPS` it returns `TlsError::Timeout`. An operation has its place until the program takes its result, or until its last copy goes away.
- During `async_shutdown`, a submit returns `NetError::Timeout`.
- Wait calls are single-consumer per operation handle.
- Timeout while waiting does not destroy the in-flight operation; later wait can retry with the same value. The wrappers that submit and wait in one call cancel it.
- Fs async submission is bounded by `LIYANA_RT_LIMIT_FS_ASYNC_OPS`; saturation returns `FsError::Timeout`.
- `async_runtime_pressure` snapshots expose `active_ops`, `queue_depth`, `op_limit`, and `queue_limit`.
- Net async pressure is process-wide:
  - `active_ops` counts the operations that are not over.
  - `queue_depth` is always 0, because each operation starts at once. `queue_limit` tells the value of `LIYANA_RT_LIMIT_NET_ASYNC_QUEUE`, which limits nothing any more.
- `std.fs.async_runtime_pressure` snapshots expose active fs task count and configured fs async op limit; current task-backed backend reports `queue_depth = 0` and `queue_limit = 0`.
- `tls_async_runtime_pressure` snapshots expose active in-flight ops plus occupied-slot pressure.
- TLS operations have no queue either: `queue_depth` mirrors occupied TLS async slots and `queue_limit` mirrors the configured TLS async slot limit.
- All failures map through existing `NetError` code mapping.

## CI and Perf Gate Mapping

- Regression tests in `tests/execution_tests.rs` cover:
  - multi-connection async flow (`exec_net_async_event_loop_multi_connection`)
  - operation limit + shutdown (`exec_net_async_queue_backpressure_and_shutdown`)
  - multi-worker concurrent service load (`exec_runtime_net_async_multi_worker_service_load_is_stable`)
  - 1000 concurrent accepts on a single thread (`exec_net_async_accept_1000_connections_single_thread`)
  - async submit+await bridge polling (`exec_async_await_submit_bridge_drives_reactor_without_task_spawn`)
  - negative async-wait paths (`exec_net_async_wait_negative_paths_are_stable`) for invalid handles, timeout retry semantics, and single-consumer re-wait behavior
  - TLS async lifecycle controls (`exec_tls_async_wait_selection_and_poll_paths_are_stable`, `exec_tls_async_cancel_reports_typed_cancelled_error`, `exec_tls_async_pressure_shutdown_and_backpressure_are_deterministic`, `exec_runtime_tls_async_lifecycle_sustained_churn_is_leak_free`)
- CI example coverage in `scripts/ci/examples.sh` checks `examples/io/async_net_event_loop.liy` and runs it.
- CI also includes `examples/io/async_await_submit_bridge.liy` in both check and run gates.
- CI also includes `examples/io/async_net_worker_pool.liy` in both check and run gates for concurrent multi-connection worker-pool coverage.
- CI also includes `examples/io/fs_async_tasks.liy` in both check and run gates for filesystem async coverage. The leak gate also runs `examples/io/fs_async_await_bridge.liy` and `examples/io/fs_async_runtime_controls.liy`.
- CI also includes `examples/io/tls_async_submit_wait.liy` in both check and run gates for TLS async submit/wait contract coverage.
- CI also includes `examples/io/async_lifecycle_controls.liy` in both check and run gates for lifecycle controls coverage.
- Runnable wait-many orchestration example: `examples/io/async_wait_many_orchestration.liy`.
- Runnable pressure-gating example: `examples/io/async_runtime_pressure_gating.liy`.
- Perf gate baseline is `benchmarks/service_baseline/async-net-gate.v1.json`:
  - scenario: `rest_async_echo_1000_connections`
  - encoded load: `connections = 1000`
  - baseline timings: `thread_per_connection_ms = 420.0`, `event_loop_ms = 180.0`
  - gate: `max_ratio = 0.8` (`event_loop_ms / thread_per_connection_ms` must stay <= `0.8`)
