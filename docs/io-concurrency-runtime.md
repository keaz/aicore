# Concurrency Runtime (IO-T5)

See also the complete IO runtime guide: `docs/io-runtime/README.md`.

This document defines `std.concurrent` behavior, runtime ABI, and operational guarantees.

## Overview

`std.concurrent` provides bounded, explicit-effect concurrency primitives:

- Generic task lifecycle: `spawn`, `join`, `join_value`, `spawn_named`
- Scoped concurrency: `scoped`, `scope_spawn`, `scope_join_all`, `scope_cancel`
- Legacy task compatibility: `spawn_task`, `join_task`, `timeout_task`, `cancel_task`
- Structured task orchestration: `spawn_group`, `timeout_task`, `select_first`
- Generic channels: `Sender[T]` / `Receiver[T]` with buffered creation, blocking/non-blocking send/recv
- Typed channel selection: `select2` and `select_any`
- Legacy compatibility: `IntChannel` and `*_int` channel APIs remain available during migration
- Generic synchronization: `Mutex[T]`, `MutexGuard[T]`, `RwLock[T]`
- Shared ownership: `Arc[T]` with atomic reference counting
- Lock-free primitives: `AtomicInt`, `AtomicBool` with sequentially-consistent operations
- Per-thread state: `ThreadLocal[T]` with lazy initialization per thread
- Legacy synchronization compatibility: `IntMutex` with `lock_int`, `unlock_int`, `close_mutex`
- Compile-time thread-safety checks: marker traits `Send[T]` / `Sync[T]` with `Send` enforcement on cross-thread payload APIs

All APIs are `effects { concurrency }`.

Related runtime note:
- `std.net` async submit/wait operations (`async_*`) also require `effects { concurrency }` and are backed by the async reactor loop documented in `docs/async-event-loop.md`.
- `await` submit-bridge lowering (`await Result[Async*Op, NetError|TlsError]`) polls those reactor operations cooperatively via runtime async poll helpers.

## Runtime Support Matrix

| Capability | Status | Evidence anchor |
|---|---|---|
| Generic `std.concurrent` task/channel/sync APIs | Supported | Runtime ABI symbols documented below and covered by `tests/execution_tests.rs` + `tests/e8_concurrency_stress_tests.rs` |
| Fixed-width wrapper surface (`*_u32`, typed handle/count aliases) | Supported | Type/API contracts in this doc and execution/unit coverage for wrapper helpers |
| `std.net` async operations requiring `effects { concurrency }` | Supported | Async reactor runtime in `docs/async-event-loop.md` with submit/wait/poll/cancel coverage |
| `await` submit bridge for async net/tls handles | Supported | Cooperative poll helper usage (`aic_rt_async_poll_int`, `aic_rt_async_poll_string`) and async bridge execution coverage |
| Linux/macOS concurrency runtime paths | Supported | Full task/channel/mutex/rwlock/arc/atomic behavior implemented |
| Windows concurrency runtime paths | Supported (client-runtime scope) | Shared runtime backend in `src/codegen/runtime/part03.c` + Windows CI smoke coverage for `exec_concurrency_worker_pool_is_deterministic` alongside async/net coordination tests |

## Types

```aic
enum ConcurrencyError {
    NotFound,
    Timeout,
    Cancelled,
    InvalidInput,
    Panic,
    Closed,
    Io,
}

enum ChannelError {
    Closed,
    Full,
    Empty,
    Timeout,
}

trait Send[T];
trait Sync[T];

type ConcurrencyCapacityU32 = UInt32;
type ConcurrencyIndexU32 = UInt32;
type ConcurrencyHandleU32 = UInt32;
type ConcurrencyPayloadIdU32 = UInt32;
type ConcurrencyCountU32 = UInt32;

enum GuardKind { MutexGuardKind, RwLockWriteGuardKind }

struct Task[T] { handle: Int }
struct Scope { handle: Int }
struct Sender[T] { handle: Int }
struct Receiver[T] { handle: Int }
enum SelectResult[A, B] { First(A), Second(B), Timeout, Closed }
struct IntTaskSelection { task_index: Int, value: Int }
struct IntTaskSelectionU32 { task_index: ConcurrencyIndexU32, value: Int }
struct IntChannel { handle: Int }
struct IntChannelSelection { channel_index: Int, value: Int }
struct IntChannelSelectionU32 { channel_index: ConcurrencyIndexU32, value: Int }
struct IntMutex { handle: Int }
struct Arc[T] { handle: Int }
struct AtomicInt { handle: Int }
struct AtomicBool { handle: Int }
struct ThreadLocal[T] { handle: Int }
struct Mutex[T] { handle: Int }
struct MutexGuard[T] { handle: Int, guard_kind: GuardKind, value: T }
struct RwLock[T] { handle: Int }
struct IntRwLock { handle: Int }
```

## API

Typechecker compatibility rule: `std.concurrent.spawn`, `spawn_named`, `scope_spawn`, `send`, and `try_send`
enforce that payload type `T` is `Send` at compile time, while keeping stable public signatures. The same holds for `try_spawn`, `try_spawn_named` and `try_scope_spawn`.
A task runs its closure later, so the effects of the closure count for the function that starts the task, except `panic`: `join` returns a panic as `Err(Panic)` ([Effect variables](reference/effects.md#effect-variables)).
Fixed-width wrappers are additive: legacy `Int` signatures remain available for runtime/backward compatibility.

```aic fragment
fn try_spawn[T, effect E](f: Fn() -> T effects { panic, E }) -> Result[Task[T], ConcurrencyError] effects { concurrency, E } capabilities { concurrency }
fn try_spawn_named[T, effect E](name: String, f: Fn() -> T effects { panic, E }) -> Result[Task[T], ConcurrencyError] effects { concurrency, E } capabilities { concurrency }
fn join[T](task: Task[T]) -> Result[T, ConcurrencyError] effects { concurrency }
fn join_value[T](task: Task[T]) -> Result[T, ConcurrencyError] effects { concurrency }
fn task_handle_u32[T](task: Task[T]) -> Result[ConcurrencyHandleU32, ConcurrencyError]
fn scope_handle_u32(scope: Scope) -> Result[ConcurrencyHandleU32, ConcurrencyError]
fn sender_handle_u32[T](tx: Sender[T]) -> Result[ConcurrencyHandleU32, ConcurrencyError]
fn receiver_handle_u32[T](rx: Receiver[T]) -> Result[ConcurrencyHandleU32, ConcurrencyError]

fn try_scoped[T, effect E](f: Fn(Scope) -> T effects { E }) -> Result[T, ConcurrencyError] effects { concurrency, E } capabilities { concurrency }
fn try_scope_spawn[T, effect E](scope: Scope, f: Fn() -> T effects { panic, E }) -> Result[Task[T], ConcurrencyError] effects { concurrency, E }
fn scope_join_all(scope: Scope) -> Result[Bool, ConcurrencyError] effects { concurrency }
fn scope_cancel(scope: Scope) -> Result[Bool, ConcurrencyError] effects { concurrency }

fn spawn_task(value: Int, delay_ms: Int) -> Result[Task[Int], ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn join_task(task: Task[Int]) -> Result[Int, ConcurrencyError] effects { concurrency }
fn timeout_task(task: Task[Int], timeout_ms: Int) -> Result[Int, ConcurrencyError] effects { concurrency }
fn cancel_task(task: Task[Int]) -> Result[Bool, ConcurrencyError] effects { concurrency }
fn spawn_group(values: Vec[Int], delay_ms: Int) -> Result[Vec[Int], ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn select_first(tasks: Vec[Task[Int]], timeout_ms: Int) -> Result[IntTaskSelection, ConcurrencyError] effects { concurrency }
fn select_first_u32(tasks: Vec[Task[Int]], timeout_ms: Int) -> Result[IntTaskSelectionU32, ConcurrencyError] effects { concurrency }

fn try_channel[T]() -> Result[(Sender[T], Receiver[T]), ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn try_buffered_channel_u32[T](capacity: ConcurrencyCapacityU32) -> Result[(Sender[T], Receiver[T]), ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn try_buffered_channel[T](capacity: Int) -> Result[(Sender[T], Receiver[T]), ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn send[T](tx: Sender[T], value: T) -> Result[Bool, ChannelError] effects { concurrency }
fn recv[T](rx: Receiver[T]) -> Result[T, ChannelError] effects { concurrency }
fn try_send[T](tx: Sender[T], value: T) -> Result[Bool, ChannelError] effects { concurrency }
fn try_recv[T](rx: Receiver[T]) -> Result[T, ChannelError] effects { concurrency }
fn recv_timeout[T](rx: Receiver[T], timeout_ms: Int) -> Result[T, ChannelError] effects { concurrency }
fn send_bytes(tx: Sender[Bytes], value: Bytes) -> Result[Bool, ChannelError] effects { concurrency }
fn try_send_bytes(tx: Sender[Bytes], value: Bytes) -> Result[Bool, ChannelError] effects { concurrency }
fn recv_bytes(rx: Receiver[Bytes]) -> Result[Bytes, ChannelError] effects { concurrency }
fn try_recv_bytes(rx: Receiver[Bytes]) -> Result[Bytes, ChannelError] effects { concurrency }
fn recv_bytes_timeout(rx: Receiver[Bytes], timeout_ms: Int) -> Result[Bytes, ChannelError] effects { concurrency }
fn select2[A, B](rx1: Receiver[A], rx2: Receiver[B], timeout_ms: Int) -> SelectResult[A, B] effects { concurrency }
fn select_any[T](receivers: Vec[Receiver[T]], timeout_ms: Int) -> Result[(Int, T), ChannelError] effects { concurrency, env }
fn select_any_u32[T](receivers: Vec[Receiver[T]], timeout_ms: Int) -> Result[(ConcurrencyIndexU32, T), ChannelError] effects { concurrency, env }
fn close_sender[T](tx: Sender[T]) -> Result[Bool, ConcurrencyError] effects { concurrency }
fn close_receiver[T](rx: Receiver[T]) -> Result[Bool, ConcurrencyError] effects { concurrency }
fn store_payload_for_channel_u32[T](value: T) -> Result[ConcurrencyPayloadIdU32, ChannelError] effects { concurrency }
fn take_payload_string_u32(payload_id: ConcurrencyPayloadIdU32) -> Result[String, ChannelError] effects { concurrency }
fn take_payload_for_channel_u32[T](payload_id: ConcurrencyPayloadIdU32, hint: Receiver[T]) -> Result[T, ChannelError] effects { concurrency }
fn store_payload_for_channel[T](value: T) -> Result[Int, ChannelError] effects { concurrency }

fn channel_int(capacity: Int) -> Result[IntChannel, ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn buffered_channel_int(capacity: Int) -> Result[IntChannel, ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn channel_int_buffered(capacity: Int) -> Result[IntChannel, ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn channel_int_u32(capacity: ConcurrencyCapacityU32) -> Result[IntChannel, ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn buffered_channel_int_u32(capacity: ConcurrencyCapacityU32) -> Result[IntChannel, ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn channel_int_buffered_u32(capacity: ConcurrencyCapacityU32) -> Result[IntChannel, ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn send_int(ch: IntChannel, value: Int, timeout_ms: Int) -> Result[Bool, ConcurrencyError] effects { concurrency }
fn recv_int(ch: IntChannel, timeout_ms: Int) -> Result[Int, ConcurrencyError] effects { concurrency }
fn try_send_int(ch: IntChannel, value: Int) -> Result[Bool, ChannelError] effects { concurrency }
fn try_recv_int(ch: IntChannel) -> Result[Int, ChannelError] effects { concurrency }
fn select_recv_int(ch1: IntChannel, ch2: IntChannel, timeout_ms: Int) -> Result[IntChannelSelection, ChannelError] effects { concurrency }
fn select_recv_int_u32(ch1: IntChannel, ch2: IntChannel, timeout_ms: Int) -> Result[IntChannelSelectionU32, ChannelError] effects { concurrency }
fn close_channel(ch: IntChannel) -> Result[Bool, ConcurrencyError] effects { concurrency }

fn mutex_int(initial: Int) -> Result[IntMutex, ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn lock_int(mutex: IntMutex, timeout_ms: Int) -> Result[Int, ConcurrencyError] effects { concurrency }
fn unlock_int(mutex: IntMutex, value: Int) -> Result[Bool, ConcurrencyError] effects { concurrency }
fn close_mutex(mutex: IntMutex) -> Result[Bool, ConcurrencyError] effects { concurrency }

fn try_arc_new[T](value: T) -> Result[Arc[T], ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn try_arc_clone[T](a: Arc[T]) -> Result[Arc[T], ConcurrencyError] effects { concurrency }
fn arc_handle_u32[T](a: Arc[T]) -> Result[ConcurrencyHandleU32, ConcurrencyError]
fn arc_get[T](a: Arc[T]) -> Result[T, ConcurrencyError] effects { concurrency }
fn arc_strong_count[T](a: Arc[T]) -> Int effects { concurrency }
fn arc_strong_count_u32[T](a: Arc[T]) -> Result[ConcurrencyCountU32, ConcurrencyError] effects { concurrency }
fn try_atomic_int(initial: Int) -> Result[AtomicInt, ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn atomic_load(a: AtomicInt) -> Int effects { concurrency }
fn atomic_store(a: AtomicInt, value: Int) -> () effects { concurrency }
fn atomic_add(a: AtomicInt, delta: Int) -> Int effects { concurrency }
fn atomic_sub(a: AtomicInt, delta: Int) -> Int effects { concurrency }
fn atomic_cas(a: AtomicInt, expected: Int, desired: Int) -> Bool effects { concurrency }
fn try_atomic_bool(initial: Bool) -> Result[AtomicBool, ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn atomic_load_bool(a: AtomicBool) -> Bool effects { concurrency }
fn atomic_store_bool(a: AtomicBool, value: Bool) -> () effects { concurrency }
fn atomic_swap_bool(a: AtomicBool, desired: Bool) -> Bool effects { concurrency }
fn try_thread_local[T, effect E](init: Fn() -> T effects { E }) -> Result[ThreadLocal[T], ConcurrencyError] effects { concurrency, E } capabilities { concurrency }
fn tl_get[T](tl: ThreadLocal[T]) -> T effects { concurrency }
fn tl_set[T](tl: ThreadLocal[T], value: T) -> () effects { concurrency }

fn try_new_mutex[T](value: T) -> Result[Mutex[T], ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn lock[T](m: Mutex[T]) -> Result[MutexGuard[T], ConcurrencyError] effects { concurrency }
fn try_lock[T](m: Mutex[T]) -> Result[MutexGuard[T], ConcurrencyError] effects { concurrency }
fn lock_timeout[T](m: Mutex[T], ms: Int) -> Result[MutexGuard[T], ConcurrencyError] effects { concurrency }
fn guard_value[T](g: MutexGuard[T]) -> T
fn guard_set[T](g: MutexGuard[T], value: T) -> MutexGuard[T]
fn unlock_guard[T](g: MutexGuard[T]) -> () effects { concurrency }
fn clear_panic[T](m: Mutex[T]) -> Result[Bool, ConcurrencyError] effects { concurrency }
fn close_lock[T](m: Mutex[T]) -> Result[Bool, ConcurrencyError] effects { concurrency }

fn try_new_rwlock[T](value: T) -> Result[RwLock[T], ConcurrencyError] effects { concurrency } capabilities { concurrency }
fn read_lock[T](rw: RwLock[T]) -> Result[T, ConcurrencyError] effects { concurrency }
fn write_lock[T](rw: RwLock[T]) -> Result[MutexGuard[T], ConcurrencyError] effects { concurrency }
fn close_rwlock[T](rw: RwLock[T]) -> Result[Bool, ConcurrencyError] effects { concurrency }
```

## Constructors

The runtime can have no room for a new object, so each function that creates one
returns a `Result`: `try_channel`, `try_buffered_channel`,
`try_spawn`, `try_spawn_named`, `try_scoped`, `try_scope_spawn`, `try_arc_new`,
`try_arc_clone`, `try_atomic_int`, `try_atomic_bool`, `try_thread_local`,
`try_new_mutex` and `try_new_rwlock`. `Io` means that there is no room. A value
or closure that the function got is dropped then.

- Name the type of a channel in the call, because no argument shows it:
  `let (tx, rx) = try_buffered_channel::[String](8)?;`.
- `?` needs a function that returns a `Result` with `ConcurrencyError`. Elsewhere
  use `let Ok(task) = try_spawn(work) else { return 1; };`.
- The same functions without `try_` are deprecated (`E6001`). After a failure
  they return an object with handle `0`, and every operation on it fails later,
  far from the cause. `std.pool` and the examples use the `try_` functions.

## Channels and Locks Close Themselves

`Sender`, `Receiver`, `Mutex[T]` and `RwLock[T]` can have any number of copies, in
several threads. The channel or lock counts them, and the last copy that goes away
closes it. A program needs no close call.
[`examples/io/channels_close_themselves.aic`](../examples/io/channels_close_themselves.aic)
shows this.

| What goes away | What happens |
|---|---|
| The last `Sender` | The receivers get the values that are still in the channel, and then `Closed`. A waiting receiver wakes up. So a worker that reads until `Closed` ends when its producers are done. |
| The last `Receiver` | The values in the channel are dropped, and senders get `Closed`. A waiting sender wakes up. |
| The last `Mutex[T]` or `RwLock[T]` | The value is dropped. While a guard holds the lock, this happens at the end of the guard. |
| A `MutexGuard[T]` | The lock gets its value back and opens, as with `unlock_guard`. This also happens on an early return or `?`. When a panic ends the guard, the lock is marked too (see below). |

- A copy counts wherever it is: in a local, a field, a container, a closure, a task
  or a message. A copy in a local goes away at the end of its scope. When its last use
  gives it away, for example to the closure of a task or to `send`, the new owner has
  it from then on.
- A receiver waits for ever when a `Sender` that nobody uses is still there, often in
  the function that started the threads. Make the channel in a block of its own, so
  that both ends of this function go away before you wait.
- `close_sender`, `close_receiver`, `close_lock` and `close_rwlock` close the object
  early, for all copies. Every operation on another copy fails with `Closed` then,
  and closing it again returns `Ok(true)`.
- A panic that ends a guard marks the lock, because the value can be half changed.
  `lock`, `read_lock` and `write_lock` return `Err(Panic)` until `clear_panic(m)` or
  `clear_rwlock_panic(rw)` removes the mark. See
  [Going on after a panic](reference/memory.md#going-on-after-a-panic).
- When you move the value out of a guard (`let value = guard.value;` with a value
  that has one owner), the guard has nothing to give back, so its end closes the lock.
- A channel or lock can hold a copy of itself, for example a `Mutex` in the struct
  that the same mutex protects. Such a cycle is never closed. `--check-leaks` reports
  it by type. Close it with `close_lock` or `close_receiver`.
- The number of channels, locks and `Arc` values has no fixed limit. Set
  `AIC_RT_LIMIT_CONC_CHANNELS`, `AIC_RT_LIMIT_CONC_MUTEXES` or
  `AIC_RT_LIMIT_CONC_ARCS` to get the error `Io` when more are open at the same time.
- `handle` is an id. Reading it makes no owner, and neither does
  `Sender { handle: id }`: keep the `Sender` itself. An id of a closed object is
  refused, also when another object uses its slot: the channel operations return
  `Closed`. An id that was never issued gives `NotFound` (`Closed` for the `try_*`
  functions).
- `IntChannel`, `IntMutex` and `IntRwLock` have one owner, which closes them.

## Tasks, Atomics and Thread-Locals End by Themselves

`Task[T]`, `AtomicInt`, `AtomicBool`, `ThreadLocal[T]` and `Pool[T]` count their copies
in the same way. No program has to join a task only to free something.
[`examples/io/tasks_end_by_themselves.aic`](../examples/io/tasks_end_by_themselves.aic)
shows this.

| What goes away | What happens |
|---|---|
| The last `Task[T]` | The task runs to its end. Then its result is dropped, in the thread of the task. A result that is there already is dropped at once. This is no cancel: call `cancel_value_task` first to end the task early. |
| A `Scope` | It has no owner. `scoped` and `try_scoped` wait for all tasks of the scope before they return, also for those without a `Task`. When such a task was cancelled or failed, the next `scope_join_all` returns the error. |
| The last `AtomicInt` or `AtomicBool` | The number is gone. |
| The last `ThreadLocal[T]` | The value of this thread is dropped. Another thread drops its own value when it ends, or when a new thread-local takes the place. |
| The last `Pool[T]` | The manager of the pool destroys all connections, and ends. |

- The result of a task goes to one `join`. Every later one, and a `cancel_value_task`,
  gets `NotFound`.
- `Task { handle: id }` is a second name and no owner. When the last owner is gone, a
  join through a second name gets `NotFound`, also while the task still runs. A join that
  waited already when the last owner went away gets the result. `select_first` does not
  wait in this sense, because it asks each task again and again.
- The thread-local values of a task are dropped before a join of the task returns.
- **The program does not wait for tasks.** When `main` returns, tasks that still run
  end at once, in the middle of their work, and no `drop` method runs for them. Join
  every task whose work matters. A run with `--check-leaks` waits up to 5 seconds for
  them, and then reports those that still run as `Task`.
- The async operations of `std.fs` are tasks and follow these rules, too:
  [Async Operations End by Themselves](#async-operations-end-by-themselves).
- Tasks, scopes, atomics and thread-locals have no fixed number. Each task has a thread,
  so the system sets a limit, often a few thousand. `try_spawn` returns `Io` then. Set
  `AIC_RT_LIMIT_CONC_TASKS` to get that error earlier; it counts the tasks whose result
  is not joined or dropped yet.
- `tl_get` of a thread-local that does not exist, for example `ThreadLocal { handle: 0 }`,
  panics, because it has no error to return.

## Async Operations End by Themselves

`AsyncIntOp` and `AsyncStringOp` of `std.net` and `std.tls`, and `AsyncFsTextOp`,
`AsyncFsBytesOp` and `AsyncFsBoolOp` of `std.fs` count their copies as `Task[T]` does. A
program does not have to wait for an operation. The last copy ends it, and never waits:

| The last copy of | Not finished | Finished |
|---|---|---|
| a receive | It is cancelled. Nothing is taken from the stream. | Its data goes back into the stream, and the next read gets it first. |
| an accept | It is cancelled. A new connection stays in the queue of the listener. | The connection is closed. |
| a send | It goes on to its end, or to its timeout. | |
| an operation of `std.fs` | It goes on to its end. Then its result is dropped. | Its result is dropped. |

- An operation gives its place back at its end. So a program that forgets sends or
  file operations faster than they end still gets `Timeout` from the next `_submit`.
- A close of the stream ends a send that still runs, also when the last owner of the
  stream goes away. Keep the stream until the peer has the data.
- Call `async_cancel_int` first to end a send early. The peer can have a part of the
  data then.
- Data that goes back keeps its place in the stream, also when several receives give
  theirs back in another order. A receive that waits already gets it within about 50 ms.
- `AsyncStringOp { handle: id }` is a second name and no owner. When the last owner is
  gone, a wait through a second name gets `NotFound` (`ProtocolError` for `std.tls`),
  also when a send still runs. A wait that started before that gets the result.
- The operations of `std.fs` have no such exception: without an owner, every wait gets
  `InvalidInput`, also one that started earlier. Give the thread that waits a copy of
  the operation.
- The number in `op.handle` only names the operation. Do not compute with it: that of
  `std.tls` is 2,305,843,009,213,693,952 (2^61) or more.
- A future that is dropped while it waits cancels its operation, also a send, and does
  not wait for it.
- When `main` returns, operations that still run end at once. `--check-leaks` reports
  those of `std.net` and `std.tls` as `AsyncOp`, and those of `std.fs` as `Task`.

[`examples/io/async_ops_end_themselves.aic`](../examples/io/async_ops_end_themselves.aic)
shows the rules.

## Objects and Threads

Every task can create, use and close its own objects while other tasks do the
same. No program needs a lock for that:
[`examples/io/maps_in_threads.aic`](../examples/io/maps_in_threads.aic) runs four
tasks that work with their own maps, sets and buffers. An id of a closed object
is refused, also after another object took over its place in the table.

When several tasks use *one* object, the runtime stays intact, and the calls
have this effect:

| Object | Several threads at the same time |
|---|---|
| `Map`, `Set` | One call at a time. Only calls on the same map wait for each other. Several calls are not one step: another thread can come between `get` and `insert`. Use a `Mutex` for that. Once a second thread can reach a map, keys and values are copied in full on their way in and out. |
| `ByteBuffer` | One call at a time. All threads share one position. |
| `FileHandle` | Calls run one after the other, in any order. `file_close` ends the handle at once; a call that already runs finishes first. |
| `ProcHandle` | One thread gets the result of `wait`; the others get `UnknownProcess`. `kill` and `is_running` work while another thread waits. The end of the owner does not stop the process or a thread that waits for it. |
| TCP and UDP sockets, listeners | Calls run at the same time. A close, also by the end of the owner, wakes the threads that wait for the socket; they return `ConnectionClosed` within about 50 ms. |
| `TlsStream` | One thread can send while another one receives. Two messages are sent one after the other. A close, also by the end of the owner, ends waiting calls with `ConnectionClosed`. |
| Async operations of `std.net` and `std.tls` | Any thread can wait, poll or cancel. One waiting thread gets the result. |
| `Router` | `add_route` and `match_route` run one at a time for each router. |
| `Task` | One `join` gets the result; the others get `NotFound`. |
| `Sender`, `Receiver`, `Mutex`, `RwLock`, `Arc`, atomics, `ThreadLocal`, `Scope` | Made to be shared. |
| Environment (`std.env`) | `env.set` and reads of the runtime use one lock. The C library reads some variables itself, for example `TZ` and the settings of the name service. Set those before you start tasks. |

Mock input and output, the log level and the random numbers can be used from all
threads. A line of `print` or of the log is never mixed with another line.

### Lock order

The runtime takes its locks in this order. Not every call needs all of them, and
no call takes them in another order.

1. The lock of the queue of async operations, or the lock of a scope.
2. The lock of one object: a channel, an async operation, a router, a TLS
   stream, an `Arc` or a payload.
3. The lock of a map or buffer, and the lock for the non-blocking mode of
   sockets.
4. The lock of the environment or of the mock streams.
5. The lock of the leak check (`--check-leaks`).

No lock is held while a thread waits for a socket, a process, a task or a timer.
A file is different: the C library holds the lock of the stream during a read or
write.

## Arc Usage Pattern

Idiomatic shared mutable state uses `Arc[Mutex[T]]`. The task closure can match on `arc_get` and `lock` inline: names bound by `match` arms and `if let` inside a closure are locals of the closure, not captures, and module-qualified calls such as `map.get` work there too.

```aic
import std.concurrent;
import std.map;

fn start_counter() -> Result[Task[Int], ConcurrencyError] effects { concurrency, env } capabilities { concurrency, env } {
    let base: Map[String, Int] = map.new_map();
    let seeded = map.insert(base, "count", 0);
    let shared: Arc[Mutex[Map[String, Int]]] = try_arc_new(try_new_mutex(seeded)?)?;

    let worker_shared: Arc[Mutex[Map[String, Int]]] = try_arc_clone(shared)?;
    try_spawn_named("worker", || -> Int {
        match arc_get(worker_shared) {
            Ok(mutex) => match lock(mutex) {
                Ok(g) => {
                    let current = match map.get(g.value, "count") { Some(v) => v, None => 0 };
                    let next = map.insert(g.value, "count", current + 1);
                    unlock_guard(guard_set(g, next));
                    1
                },
                Err(_) => 0,
            },
            Err(_) => 0,
        }
    })
}
```

## Atomic Usage Pattern

Use atomics for lock-free counters/flags where shared mutable state does not require compound invariants:

```aic
import std.concurrent;
import std.vec;

fn count_in_tasks() -> Result[Vec[Task[Int]], ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let counter = try_atomic_int(0)?;
    let mut tasks: Vec[Task[Int]] = vec.new_vec();
    let mut i = 0;
    while i < 10 {
        tasks = vec.push(tasks, try_spawn(|| -> Int {
            let mut j = 0;
            while j < 1000 {
                let _old = atomic_add(counter, 1);
                j = j + 1;
            };
            1
        })?);
        i = i + 1;
    };
    // counter == 10000 after the caller joins every task
    Ok(tasks)
}
```

## Thread-Local Usage Pattern

Use `ThreadLocal[T]` when each thread should own an independent copy of state without lock contention:

```aic
import std.concurrent;

fn thread_local_demo() -> Result[Int, ConcurrencyError] effects { concurrency } capabilities { concurrency } {
    let init_runs = try_atomic_int(0)?;
    let tl = try_thread_local(|| -> Int {
        let _old = atomic_add(init_runs, 1);
        5
    })?;

    let _task: Task[Int] = try_spawn(|| -> Int {
        tl_set(tl, 11);
        tl_get(tl) // 11 in this worker thread
    })?;

    Ok(tl_get(tl)) // 5 in main thread
}
```

Key guarantees:
- Values are isolated per thread.
- Initialization is lazy: the `init` closure runs on first `tl_get` per thread.
- `tl_get`/`tl_set` avoid cross-thread locking because each thread owns its local value.

## Migration Strategy (Legacy -> Generic)

Preferred APIs are `Sender[T]` / `Receiver[T]` + generic `send/recv` operations.
Legacy `IntChannel` APIs remain available for compatibility during migration and emit deterministic `E6001` warnings with replacement hints.

Legacy-to-preferred mapping:

- `channel_int(cap)` -> `try_buffered_channel::[Int](cap)`
- `buffered_channel_int(cap)` -> `try_buffered_channel::[Int](cap)`
- `channel_int_buffered(cap)` -> `try_buffered_channel::[Int](cap)`
- `send_int(ch, value, timeout)` -> `send(Sender { handle: ch.handle }, value)` (or migrate producer to typed sender)
- `recv_int(ch, timeout)` -> `recv_timeout(Receiver { handle: ch.handle }, timeout)` (or migrate consumer to typed receiver)
- `try_send_int(ch, value)` -> `try_send(Sender { handle: ch.handle }, value)`
- `try_recv_int(ch)` -> `try_recv(Receiver { handle: ch.handle })`
- `select_recv_int(ch1, ch2, timeout)` -> `select2(Receiver { handle: ch1.handle }, Receiver { handle: ch2.handle }, timeout)`

- `close_channel(ch)` -> nothing: the channel [closes itself](#channels-and-locks-close-themselves). To close it early, `close_sender(tx)`, or `close_receiver(rx)` to discard what waits in the channel
- `mutex_int` / `lock_int` / `unlock_int` -> `try_new_mutex(value)` / `lock(m)` / `unlock_guard(g)`
- `close_mutex(m)` -> nothing, or `close_lock(m)` to close it early
- the constructors without `try_` -> the ones with it, see [Constructors](#constructors)

More changes for old code:

- `Task` + `spawn_task(value, delay_ms)` -> `Task[T]` + closure-based `try_spawn(fn() -> T)`
- Named/structured threads:
  - `try_spawn_named("worker-a", || -> T { ... })` for debuggable thread labels
  - `try_scoped(|scope| -> T { let _t = try_scope_spawn(scope, || -> U { ... }); ... })` for join-on-scope-exit guarantees
- During transition, legacy forms remain supported and should be migrated incrementally with deterministic diagnostics.

Sunset policy:

- Legacy `IntChannel` and `IntMutex` APIs, and the constructors that return a zero handle, are compatibility wrappers in the 0.2.x line.
- New code should use generic APIs by default.
- Agent migrations should treat `E6001` warnings as actionable and rewrite callsites incrementally.

## Runtime Semantics

- Generic task scheduler:
  - Runtime uses one host thread for each task. The tables of handles and payloads grow as needed. All tables can be used by several threads at the same time; see [Objects and Threads](#objects-and-threads).
  - Fixed-width wrapper surfaces expose those non-negative domains as `ConcurrencyHandleU32` and `ConcurrencyPayloadIdU32`.
  - `try_spawn(f)` executes closure `f` on a dedicated worker thread and returns `Task[T]`.
  - `join(task)` / `join_value(task)` block until completion and return the result of the closure itself, without a copy.
  - `try_spawn_named(name, f)` behaves like `try_spawn`, additionally attaching best-effort OS thread names on supported platforms.
- Scoped threads:
  - `try_scoped(f)` creates a runtime scope, executes `f(scope)`, and always performs `scope_join_all` + scope close before returning.
  - `try_scope_spawn(scope, f)` ties child task lifecycle to the owning scope.
  - `scope_cancel(scope)` requests cooperative cancellation for all tasks currently tracked by that scope.
- Structured fork-join:
  - `spawn_group(values, delay_ms)` spawns one task per input value, executes them in parallel, and joins in input order.
  - Success path returns ordered outputs where each element follows task semantics (`value * 2`).
  - If any child fails (`Cancelled`, `Panic`, etc.), remaining children are cooperatively cancelled and joined before returning the error.
- Deadline wrapper:
  - `timeout_task(task, timeout_ms)` waits up to the deadline for completion.
  - On deadline expiry it returns `Err(Timeout)`, and runtime performs `cancel + join` cleanup to avoid leaked/zombie worker threads.
- First-completion race:
  - `select_first(tasks, timeout_ms)` returns the first completed task as `{ task_index, value }`.
  - Remaining tasks in the input vector are cooperatively cancelled and joined before the function returns.
  - Empty task vectors or negative timeout values return `Err(InvalidInput)`.
- Buffered channel creation:
  - `channel_int`, `buffered_channel_int`, and `channel_int_buffered` create bounded buffered channels.
  - Capacity must be positive and within runtime limits.
- Generic channel payload transport:
  - `send[T]` moves the value into a payload slot. Storage that the sender keeps using is copied, see [Values that cross threads](reference/memory.md#values-that-cross-threads). Values that are never received are released when the last receiver goes away.
  - Channel runtime transports payload IDs across thread boundaries.
  - `ConcurrencyPayloadIdU32` wrappers provide the fixed-width view; legacy `Int` payload-id paths remain for ABI parity.
  - `recv[T]`/`try_recv[T]`/`recv_timeout[T]` move the value out of its payload slot.
  - On send failure paths, staged payloads are dropped to avoid payload-slot leaks.
  - `send_bytes`/`try_send_bytes` and `recv_bytes`/`try_recv_bytes`/`recv_bytes_timeout` do the same as the generic functions with `Bytes`.
  - No value goes through JSON. A program that needs JSON text sends a `String` that it made with `std.json`.
- Backpressure when full:
  - `send_int` blocks while channel is full, up to `timeout_ms`.
  - If no space is available before deadline, `send_int` returns `Err(Timeout)`.
- Non-blocking channel operations:
  - `try_send_int` returns `Err(Full)` when buffer is full and `Err(Closed)` when closed.
  - `try_recv_int` returns `Err(Empty)` when buffer is empty but open, and `Err(Closed)` when closed and drained.
- Select over int channels:
  - `select_recv_int(ch1, ch2, timeout_ms)` waits for the first available receive across two channels.
  - Return payload includes selected channel index (`0` or `1`) and received value.
  - Selection alternates polling order between channels to reduce starvation.
- Typed select helpers:
  - `select2(rx1, rx2, timeout_ms)` returns `SelectResult[A, B]`:
    - `First(a)`: first receiver won.
    - `Second(b)`: second receiver won.
    - `Timeout`: timeout.
    - `Closed`: channel closed/invalid payload path.
  - `select_any(receivers, timeout_ms)` supports fan-in for `N` same-typed receivers and returns `(receiver_index, value)` (`effects { concurrency, env }`).
  - `select_any_u32(receivers, timeout_ms)` is the phase-1 fixed-width wrapper that returns `ConcurrencyIndexU32` indices.
  - `select_any` probes receivers in rotating order and uses bounded 1ms waits to avoid fixed-index starvation.
- Fixed-width phase-1 wrappers:
  - `*_u32` capacity wrappers migrate non-negative queue/capacity arguments to `ConcurrencyCapacityU32`.
  - `select_first_u32` / `select_recv_int_u32` / `select_any_u32` migrate selection indices to `ConcurrencyIndexU32`.
  - Handle/payload/counter domains now expose additive aliases: `ConcurrencyHandleU32`, `ConcurrencyPayloadIdU32`, and `ConcurrencyCountU32`.
  - `arc_strong_count_u32` provides the fixed-width Arc strong-count surface.
  - Legacy `Int` signatures remain available for compatibility/runtime parity.
- Scalar taxonomy artifact for this wave: `docs/io-fixed-width-taxonomy-wave2.md`.
- Cancellation:
  - `cancel_task` is cooperative and returns `Ok(true)` when cancellation was requested before completion.
  - `join_task` on a cancelled task returns `Err(Cancelled)`.
  - Structured helpers (`spawn_group`, `select_first`, `timeout_task`) use runtime cancellation scopes/tokens for child-task propagation and enforce join-on-exit cleanup.
- Panic propagation:
  - A panic in a task writes its message, releases everything that the task owns ([Panics](reference/memory.md#panics)) and ends the task. Joining it returns `Err(Panic)`, and the other tasks go on.
  - Negative task input (`value < 0`) is treated as runtime task panic.
  - `join_task` returns `Err(Panic)` for that task.
  - `panic.catch` of `std.panic` stops a panic without a task.
  - A lock whose guard a panic ended returns `Err(Panic)` until `clear_panic` or `clear_rwlock_panic`. `IntMutex` and `IntRwLock` have no guard, so nothing marks them.
- Channel shutdown:
  - The last `Sender`, the last `Receiver` and `close_channel` close the channel and wake blocked producers/consumers.
  - Blocking receives on empty closed channel return `Err(Closed)`.
- Locking and liveness:
  - `lock_int` uses bounded wait via `timeout_ms` and returns `Err(Timeout)` if lock cannot be acquired.
  - `Mutex[T]` stores typed payloads via concurrency payload slots and exposes updates through `MutexGuard[T]`.
  - `MutexGuard[T].guard_kind` uses typed discriminator `GuardKind` (`MutexGuardKind` or `RwLockWriteGuardKind`) instead of raw sentinel integers.
  - `RwLock[T]` supports concurrent read access and exclusive write access.
  - `lock` and `write_lock` move the value into the guard, and `unlock_guard` moves it back. A guard has one owner: a use after `unlock_guard`, or of the old guard after `guard_set`, is `E1277`. A guard that goes out of scope gives its lock back too. `read_lock` returns a value that shares the storage of the stored one.
- Arc shared ownership:
  - `try_arc_new` moves its value behind a handle. `arc_get` returns a value that shares the storage of the stored one, for every size at the same cost.
  - `try_arc_clone` increments the Arc refcount under the lock of that Arc.
  - Every `Arc[T]` value counts as one owner and releases its count when it goes away, also inside a field, container, closure or task; `try_arc_clone` makes another owner, and `let b = a;` moves it.
  - `arc_release` is runtime-managed and decrements the refcount under the same lock.
  - Arc payload storage is freed automatically when strong count reaches `0`.
  - `arc_strong_count_u32` is additive and returns `Result[ConcurrencyCountU32, ConcurrencyError]`; `arc_strong_count` remains available for legacy `Int` callers.
  - `Arc[T]` is treated as a thread-safe wrapper and supports `Arc[Mutex[T]]` for shared mutable state.
- Lock-free atomics:
  - `atomic_add`/`atomic_sub` lower to host `fetch_add`/`fetch_sub` with sequential consistency.
  - `atomic_cas` lowers to compare-and-swap (`compare_exchange`) with sequential consistency.
  - `atomic_*_bool` operations map to sequentially-consistent load/store/swap on bool slots.
  - Atomic handle allocation takes a slot from a lock-free list of free slots.
- Thread-local storage:
  - `try_thread_local(init)` registers an init closure and value layout for per-thread storage.
  - `tl_get` lazily initializes the current thread value on first access, then returns that thread's copy.
  - `tl_set` updates only the current thread's value and does not affect other threads.

## Error-Code Mapping

Runtime codegen maps host/runtime status codes to `ConcurrencyError`:

- `1 -> NotFound`
- `2 -> Timeout`
- `3 -> Cancelled`
- `4 -> InvalidInput`
- `5 -> Panic`
- `6 -> Closed`
- `7 -> Io`

Runtime codegen maps channel status codes to `ChannelError`:

- `2 -> Timeout`
- `6 -> Closed`
- `8 -> Full`
- `9 -> Empty`

## Runtime ABI

Codegen lowers to these runtime symbols:

- `aic_rt_conc_spawn`
- `aic_rt_conc_spawn_fn`
- `aic_rt_conc_spawn_fn_named`
- `aic_rt_conc_join`
- `aic_rt_conc_join_value`
- `aic_rt_conc_join_timeout`
- `aic_rt_conc_cancel`
- `aic_rt_conc_scope_new`
- `aic_rt_conc_scope_spawn_fn`
- `aic_rt_conc_scope_join_all`
- `aic_rt_conc_scope_cancel`
- `aic_rt_conc_scope_close`
- `aic_rt_conc_spawn_group`
- `aic_rt_conc_select_first`
- `aic_rt_conc_channel_int`
- `aic_rt_conc_channel_int_buffered`
- `aic_rt_conc_send_int`
- `aic_rt_conc_try_send_int`
- `aic_rt_conc_recv_int`
- `aic_rt_conc_try_recv_int`
- `aic_rt_conc_select_recv_int`
- `aic_rt_conc_close_channel`
- `aic_rt_conc_mutex_int`
- `aic_rt_conc_mutex_lock`
- `aic_rt_conc_mutex_unlock`
- `aic_rt_conc_mutex_close`
- `aic_rt_conc_rwlock_int`
- `aic_rt_conc_rwlock_read`
- `aic_rt_conc_rwlock_write_lock`
- `aic_rt_conc_rwlock_write_unlock`
- `aic_rt_conc_rwlock_close`
- `aic_rt_conc_payload_store`
- `aic_rt_conc_payload_store_value`
- `aic_rt_conc_payload_take`
- `aic_rt_conc_payload_take_value`
- `aic_rt_conc_payload_drop`
- `aic_rt_conc_arc_new`
- `aic_rt_conc_arc_new_value`
- `aic_rt_conc_arc_clone`
- `aic_rt_conc_arc_get`
- `aic_rt_conc_arc_get_value`
- `aic_rt_conc_arc_strong_count`
- `aic_rt_conc_arc_release`
- `aic_rt_conc_atomic_int_new`
- `aic_rt_conc_atomic_int_load`
- `aic_rt_conc_atomic_int_store`
- `aic_rt_conc_atomic_int_add`
- `aic_rt_conc_atomic_int_sub`
- `aic_rt_conc_atomic_int_cas`
- `aic_rt_conc_atomic_bool_new`
- `aic_rt_conc_atomic_bool_load`
- `aic_rt_conc_atomic_bool_store`
- `aic_rt_conc_atomic_bool_swap`
- `aic_rt_conc_tl_new`
- `aic_rt_conc_tl_get`
- `aic_rt_conc_tl_set`
- `aic_rt_async_poll_int`
- `aic_rt_async_poll_string`

`arc_strong_count_u32` is a std-level fixed-width wrapper over `aic_rt_conc_arc_strong_count` to preserve runtime ABI stability.

## Platform Limitations

- All platforms:
  - No object of this module has a fixed limit. The system limits the number of
    threads, and so of tasks that run at the same time; see
    [Tasks, Atomics and Thread-Locals End by Themselves](#tasks-atomics-and-thread-locals-end-by-themselves).
- Linux/macOS:
  - Full channel/task/mutex runtime behavior is implemented.
- Windows:
  - Existing concurrency APIs (including generic spawn/join/scoped APIs, Arc APIs, and atomic APIs) return `ConcurrencyError::Io` for unsupported runtime paths.
  - Channel try/select APIs return deterministic `ChannelError::Closed`.

## Pattern Examples

Use these curated examples as the migration and implementation baseline for agents:

- Producer-consumer:
  - `examples/io/worker_pool.aic`
  - `examples/io/generic_channel_types.aic`
- Shared state:
  - `examples/io/mutex_rwlock_shared_state.aic`
  - `examples/io/arc_mutex_shared_ownership.aic`
  - `examples/io/thread_local_isolation.aic`
- Cancellation and select:
  - `examples/io/structured_concurrency.aic`
  - `examples/io/select_multi_channel.aic`
- Migration from legacy Int-only channel APIs:
  - `examples/io/channel_migration_compat.aic`
- Misuse diagnostics (expected to fail under `aic check`):
  - `examples/verify/generic_channel_protocol_invalid.aic` (use after close; `E1277`)

CI integration:
- `scripts/ci/examples.sh check` validates positive examples plus negative diagnostics.
- `scripts/ci/examples.sh run` validates executable behavior for runnable examples.
- `tests/e8_concurrency_stress_tests.rs` provides deterministic stress/replay coverage for concurrency runtime behavior.

## Agent Troubleshooting

Common agent-facing failures and fixes:

- `E1258` (`Send` bound failure):
  - Cause: sending/spawning non-`Send` payloads (for example runtime handles) across threads.
  - Fix: move only `Send` values across thread boundaries; wrap shared mutable state as `Arc[Mutex[T]]` or pass serializable data.
- `E1277` (use of a value after a call that closed, joined or consumed it):
  - Cause: wrong order of the calls (for example `send` after `close_sender`), or a second join of one task.
  - Fix: move the use before the call. For a shared value that has to be closed here and used elsewhere, make a copy first (`let other = tx;`).
- `Err(Timeout)` on blocking channel/lock operations:
  - Cause: insufficient capacity, missing consumer, or lock contention beyond timeout budget.
  - Fix: increase channel capacity, ensure consumer/task liveness, or use non-blocking `try_*` APIs with retry policy.
- `Err(Closed)` during send/recv/select:
  - Cause: peer closed channel or selected handle already terminated.
  - Fix: treat `Closed` as terminal and unwind producer/consumer loops cleanly.
- `Err(NotFound)` for handles:
  - Cause: invalid or stale runtime handle (often from fallback/default handle values after creation failure).
  - Fix: guard creation results and avoid using wrappers when underlying runtime creation failed.

## Example

- `examples/io/worker_pool.aic`
- `examples/io/mutex_rwlock_shared_state.aic`
- `examples/io/arc_mutex_shared_ownership.aic`
- `examples/io/atomic_counter_vs_mutex.aic`
- `examples/io/thread_local_isolation.aic`
- `examples/io/channel_migration_compat.aic`
- `examples/io/generic_channel_types.aic`
- `examples/io/structured_concurrency.aic`
- `examples/io/select_multi_channel.aic`
- `examples/io/async_await_submit_bridge.aic`
- `examples/verify/generic_channel_protocol_ok.aic` (`aic check`)
- `examples/verify/generic_channel_protocol_invalid.aic` (`aic check`, expected `E1277`)
