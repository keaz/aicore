# Concurrency Runtime (IO-T5)

*For users of Liyana.*

See also the complete IO runtime guide: `docs/io-runtime/README.md`.

This document defines `std.concurrent` behavior, runtime ABI, and operational guarantees.

## Overview

`std.concurrent` provides bounded, explicit-effect concurrency primitives:

- Generic task lifecycle: `spawn`, `join`, `join_value`, `spawn_named`
- Scoped concurrency: `scoped`, `scope_spawn`, `scope_join_all`, `scope_cancel`
- Tasks with an `Int` result: `join_task`, `timeout_task`, `cancel_task`
- Generic channels: `Sender[T]` / `Receiver[T]` with buffered creation, blocking/non-blocking send/recv
- Typed channel selection: `select2` and `select_any`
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

```liyana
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

struct Task[T] { pub(crate) handle: Int }
struct Scope { pub(crate) handle: Int }
struct Sender[T] { pub(crate) handle: Int }
struct Receiver[T] { pub(crate) handle: Int }
enum SelectResult[A, B] { First(A), Second(B), Timeout, Closed }
struct IntMutex { pub(crate) handle: Int }
struct Arc[T] { pub(crate) handle: Int }
struct AtomicInt { pub(crate) handle: Int }
struct AtomicBool { pub(crate) handle: Int }
struct ThreadLocal[T] { pub(crate) handle: Int }
struct Mutex[T] { pub(crate) handle: Int }
struct MutexGuard[T] { pub(crate) handle: Int, pub(crate) guard_kind: GuardKind, value: T }
struct RwLock[T] { pub(crate) handle: Int }
struct IntRwLock { pub(crate) handle: Int }
```

## API

Typechecker compatibility rule: `std.concurrent.spawn`, `spawn_named`, `scope_spawn`, `send`, and `try_send`
enforce that payload type `T` is `Send` at compile time, while keeping stable public signatures. The same holds for `try_spawn`, `try_spawn_named`, `try_spawn_with_stack` and `try_scope_spawn`, and for both types of `try_spawn_with` and `try_scope_spawn_with`.
A task runs its closure later, so the effects of the closure count for the function that starts the task, except `panic`: `join` returns a panic as `Err(Panic)` ([Effect variables](reference/effects.md#effect-variables)).
Fixed-width wrappers are additive: legacy `Int` signatures remain available for runtime/backward compatibility.

```liyana fragment
fn try_spawn[T, effect E](f: Fn() -> T effects { panic, E }) -> Result[Task[T], ConcurrencyError] effects { concurrency, E } capabilities { concurrency }
fn try_spawn_with[V, T, effect E](value: V, f: Fn(V) -> T effects { panic, E }) -> Result[Task[T], ConcurrencyError] effects { concurrency, E } capabilities { concurrency }
fn try_spawn_named[T, effect E](name: String, f: Fn() -> T effects { panic, E }) -> Result[Task[T], ConcurrencyError] effects { concurrency, E } capabilities { concurrency }
fn try_spawn_with_stack[T, effect E](stack_bytes: Int, f: Fn() -> T effects { panic, E }) -> Result[Task[T], ConcurrencyError] effects { concurrency, E } capabilities { concurrency }
fn join[T](task: Task[T]) -> Result[T, ConcurrencyError] effects { concurrency }
fn join_value[T](task: Task[T]) -> Result[T, ConcurrencyError] effects { concurrency }
fn task_handle_u32[T](task: Task[T]) -> Result[ConcurrencyHandleU32, ConcurrencyError]
fn scope_handle_u32(scope: Scope) -> Result[ConcurrencyHandleU32, ConcurrencyError]
fn sender_handle_u32[T](tx: Sender[T]) -> Result[ConcurrencyHandleU32, ConcurrencyError]
fn receiver_handle_u32[T](rx: Receiver[T]) -> Result[ConcurrencyHandleU32, ConcurrencyError]

fn try_scoped[T, effect E](f: Fn(Scope) -> T effects { E }) -> Result[T, ConcurrencyError] effects { concurrency, E } capabilities { concurrency }
fn try_scope_spawn[T, effect E](scope: Scope, f: Fn() -> T effects { panic, E }) -> Result[Task[T], ConcurrencyError] effects { concurrency, E }
fn try_scope_spawn_with[V, T, effect E](scope: Scope, value: V, f: Fn(V) -> T effects { panic, E }) -> Result[Task[T], ConcurrencyError] effects { concurrency, E }
fn scope_join_all(scope: Scope) -> Result[Bool, ConcurrencyError] effects { concurrency }
fn scope_cancel(scope: Scope) -> Result[Bool, ConcurrencyError] effects { concurrency }

fn join_task(task: Task[Int]) -> Result[Int, ConcurrencyError] effects { concurrency }
fn timeout_task(task: Task[Int], timeout_ms: Int) -> Result[Int, ConcurrencyError] effects { concurrency }
fn cancel_task(task: Task[Int]) -> Result[Bool, ConcurrencyError] effects { concurrency }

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
fn try_thread_local[T, effect E](init: Fn() -> T effects { E }) -> Result[ThreadLocal[T], ConcurrencyError] effects { concurrency, E } capabilities { concurrency } ensures match result { Ok(tl) => tl.handle != 0, Err(_) => true }
fn tl_get[T](tl: ThreadLocal[T]) -> T effects { concurrency } requires tl.handle != 0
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
`try_spawn`, `try_spawn_with`, `try_spawn_named`, `try_spawn_with_stack`, `try_scoped`,
`try_scope_spawn`, `try_scope_spawn_with`, `try_arc_new`, `try_arc_clone`, `try_atomic_int`, `try_atomic_bool`, `try_thread_local`,
`try_new_mutex` and `try_new_rwlock`. `Io` means that there is no room. A value
or closure that the function got is dropped then.

- Name the type of a channel in the call, because no argument shows it:
  `let (tx, rx) = try_buffered_channel::[String](8)?;`.
- `?` needs a function that returns a `Result` with `ConcurrencyError`. Elsewhere
  use `let Ok(task) = try_spawn(work) else { return 1; };`.
- The same functions without `try_` are deprecated (`E6001`). After a failure
  they return an object with handle `0`, and every operation on it fails later,
  far from the cause. The examples use the `try_` functions.

## Channels and Locks Close Themselves

`Sender`, `Receiver`, `Mutex[T]` and `RwLock[T]` can have any number of copies, in
several threads. The channel or lock counts them, and the last copy that goes away
closes it. A program needs no close call.
[`examples/io/channels_close_themselves.liy`](../examples/io/channels_close_themselves.liy)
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
  The same holds for a field of the value. When you put a value back before the guard
  ends, the lock opens as usual.
- A channel or lock can hold a copy of itself, for example a `Mutex` in the struct
  that the same mutex protects. Such a cycle is never closed. `--check-leaks` reports
  it by type. Close it with `close_lock` or `close_receiver`.
- The number of channels, locks and `Arc` values has no fixed limit. Set
  `LIYANA_RT_LIMIT_CONC_CHANNELS`, `LIYANA_RT_LIMIT_CONC_MUTEXES` or
  `LIYANA_RT_LIMIT_CONC_ARCS` to get the error `Io` when more are open at the same time.
- The field `handle` belongs to `std` (`E2102`). To use a channel or lock at another
  place, keep a copy of the `Sender`, `Receiver` or lock itself. A copy that was made
  before the close is refused, also when another object uses the slot: the channel
  operations return `Closed`.
- `IntMutex` and `IntRwLock` have one owner, which closes them.

## Tasks, Atomics and Thread-Locals End by Themselves

`Task[T]`, `AtomicInt`, `AtomicBool` and `ThreadLocal[T]` count their copies
in the same way. No program has to join a task only to free something.
[`examples/io/tasks_end_by_themselves.liy`](../examples/io/tasks_end_by_themselves.liy)
shows this.

| What goes away | What happens |
|---|---|
| The last `Task[T]` | The task runs to its end. Then its result is dropped, in the thread of the task. A result that is there already is dropped at once. This is no cancel: call `cancel_value_task` first to end the task early. |
| A `Scope` | It has no owner. `scoped` and `try_scoped` wait for all tasks of the scope before they return, also for those without a `Task`. When such a task was cancelled or failed, the next `scope_join_all` returns the error. |
| The last `AtomicInt` or `AtomicBool` | The number is gone. |
| The last `ThreadLocal[T]` | The value of this thread is dropped. Another thread drops its own value when it ends, or when a new thread-local takes the place. |

- The result of a task goes to one `join`. Every later one, and a `cancel_value_task`,
  gets `NotFound`.
- The thread-local values of a task are dropped before a join of the task returns.
- **The program does not wait for tasks.** When `main` returns, tasks that still run
  end at once, in the middle of their work, and no `drop` method runs for them. Join
  every task whose work matters. A run with `--check-leaks` waits up to 5 seconds for
  them, and then reports those that still run as `Task`.
- The async operations of `std.fs` are tasks and follow these rules, too:
  [Async Operations End by Themselves](#async-operations-end-by-themselves).
- Tasks, scopes, atomics and thread-locals have no fixed number. Each task has a thread,
  so the system sets a limit, often a few thousand. `try_spawn` returns `Io` then. Set
  `LIYANA_RT_LIMIT_CONC_TASKS` to get that error earlier; it counts the tasks whose result
  is not joined or dropped yet.
- `tl_get` has no error to return, so it has the clause `requires tl.handle != 0`. It is
  always true for the result of `try_thread_local`. The result of the deprecated
  `thread_local` after a failure breaks it, and the program stops.

## Async Operations End by Themselves

`AsyncAcceptOp` of `std.net`, `AsyncIntOp` and `AsyncStringOp` of `std.net` and
`std.tls`, and `AsyncFsTextOp`,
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
  theirs back in another order. A receive that waits already gets it at once.
- Give a thread that waits a copy of the operation. The number inside of it belongs to
  `std` (`E2102`).
- A future that is dropped while it waits cancels its operation, also a send, and does
  not wait for it.
- When `main` returns, operations that still run end at once. `--check-leaks` reports
  those of `std.net` and `std.tls` as `AsyncOp`, and those of `std.fs` as `Task`.

[`examples/io/async_ops_end_themselves.liy`](../examples/io/async_ops_end_themselves.liy)
shows the rules.

## Objects and Threads

Every task can create, use and close its own objects while other tasks do the
same. No program needs a lock for that:
[`examples/io/maps_in_threads.liy`](../examples/io/maps_in_threads.liy) runs four
tasks that work with their own maps, sets and buffers. An id of a closed object
is refused, also after another object took over its place in the table.

When several tasks use *one* object, the runtime stays intact, and the calls
have this effect:

| Object | Several threads at the same time |
|---|---|
| `Map`, `Set` | One call at a time. Only calls on the same map wait for each other. Several calls are not one step: another thread can come between `get` and `insert`. Use a `Mutex` for that. Once a second thread can reach a map, keys and values are copied in full on their way in and out. |
| `ByteBuffer` | One call at a time. All threads share one position. |
| `FileHandle` | Calls run one after the other, in any order. `file_close` ends the handle at once; a call that already runs finishes first. |
| `ProcHandle` | One thread gets the result of `wait`; the others get `UnknownProcess`. `kill` and `is_running` work while another thread waits. After `is_running` returned `Ok(false)`, `wait` still gives the status. The end of the owner does not stop the process or a thread that waits for it. |
| TCP and UDP sockets, listeners | Calls run at the same time. A close, also by the end of the owner, wakes the threads that wait for the socket; they return `ConnectionClosed`. See [Threads that wait for a socket](#threads-that-wait-for-a-socket). |
| `TlsStream` | One thread can send while another one receives. Two messages are sent one after the other. A close, also by the end of the owner, wakes waiting calls at once; they return `ConnectionClosed`. |
| Async operations of `std.net` and `std.tls` | Any thread can wait, poll or cancel. One waiting thread gets the result. |
| `Task` | One `join` gets the result; the others get `NotFound`. |
| `Sender`, `Receiver`, `Mutex`, `RwLock`, `Arc`, atomics, `ThreadLocal`, `Scope` | Made to be shared. |
| Environment (`std.env`) | `env.set` and reads of the runtime use one lock. The C library reads some variables itself, for example `TZ` and the settings of the name service. Set those before you start tasks. |

Mock input and output, the log level and the random numbers can be used from all
threads. A line of `print` or of the log is never mixed with another line.

### Threads that wait for a socket

A thread in `tcp_recv`, `tcp_send`, `tcp_accept`, `udp_recv_from`, `tls_recv` or `tls_send`
sleeps until its socket is ready, the time is over, or another thread closes the handle. It
does not look again and again, so a server with thousands of quiet connections uses no
processor time for them.

- A close wakes the thread at once. A thread that began to wait less than 50 ms ago can need
  the rest of these 50 ms for a UDP socket.
- The runtime needs up to 32 file descriptors for these wake-ups in the whole process, and none
  for a connection. When the process has no descriptor left, and on Windows, a thread looks for
  a close every 50 ms.
- An async operation of `std.net` or `std.tls` needs no thread while it waits, and a close ends
  it at once. See [Async event loop](async-event-loop.md).

### Lock order

The runtime takes its locks in this order. Not every call needs all of them, and
no call takes them in another order.

1. The lock of the queue of async operations, or the lock of a scope.
2. The lock of one object: a channel, an async operation, a TLS
   stream, an `Arc` or a payload.
3. The lock of a map or buffer, the lock for the non-blocking mode of
   sockets, and the lock of a group of threads that wait for sockets.
4. The lock of the environment or of the mock streams.
5. The lock of the leak check (`--check-leaks`).

No lock is held while a thread waits for a socket, a process, a task or a timer.
A file is different: the C library holds the lock of the stream during a read or
write.

## Arc Usage Pattern

Idiomatic shared mutable state uses `Arc[Mutex[T]]`. The task closure can match on `arc_get` and `lock` inline: names bound by `match` arms and `if let` inside a closure are locals of the closure, not captures, and module-qualified calls such as `map.get` work there too.

```liyana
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

```liyana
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

```liyana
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
- Each `tl_get` returns a snapshot. A change to a map or set in it stays local to the snapshot, even inside a struct. Use `tl_set(t, map.insert(tl_get(t), key, value))` to save an update. A socket or lock in the value still refers to the same object.
- Warning `E6011` points out a discarded change to a snapshot. The checker follows direct reads and local bindings in the same block, including `?` and `let Ok(..) = .. else`. It treats a later use of the binding as an observation. It does not trace aliases through other functions.
- Initialization is lazy: the `init` closure runs on first `tl_get` per thread.
- `tl_get`/`tl_set` avoid cross-thread locking because each thread owns its local value.

## Migration Strategy (Legacy -> Generic)

`IntMutex` and the constructors that return a zero handle still exist and give an `E6001` warning that names the replacement:

- `mutex_int` / `lock_int` / `unlock_int` -> `try_new_mutex(value)` / `lock(m)` / `unlock_guard(g)`
- `close_mutex(m)` -> nothing, or `close_lock(m)` to close it early
- the constructors without `try_` -> the ones with it, see [Constructors](#constructors)

These parts are not in `std` any more. A program that uses one gets an error with the replacement:

- `spawn_task(value, delay_ms)` -> `try_spawn(|| -> Int { .. })`. A task that waits calls `sleep_ms` of `std.time`
- `spawn_group(values, delay_ms)` -> `try_scoped` with one `try_scope_spawn` for each value, then `join` for each task
- `select_first(tasks, timeout)` -> one channel: each task sends its result, and `recv_timeout(rx, timeout)` takes the first one. `timeout_task` still cancels a task that is too late
- `channel_int(cap)`, `buffered_channel_int(cap)` and `channel_int_buffered(cap)` -> `try_buffered_channel::[Int](cap)`, and the forms with `_u32` -> `try_buffered_channel_u32::[Int](cap)`
- `IntChannel` -> a `Sender[Int]` and a `Receiver[Int]`
- `send_int(ch, value, timeout)` -> `send(tx, value)`. It waits for a free place without a limit; `try_send` does not wait
- `recv_int(ch, timeout)` -> `recv_timeout(rx, timeout)`
- `try_send_int(ch, value)` -> `try_send(tx, value)`
- `try_recv_int(ch)` -> `try_recv(rx)`
- `select_recv_int(ch1, ch2, timeout)` -> `select2(rx1, rx2, timeout)`
- `close_channel(ch)` -> nothing: the channel [closes itself](#channels-and-locks-close-themselves). To close it early, `close_sender(tx)`, or `close_receiver(rx)` to discard what waits in the channel

`examples/io/structured_concurrency.liy` shows a group of tasks, a race and a task that is too late.

## Runtime Semantics

- Generic task scheduler:
  - Runtime uses one host thread for each task. The tables of handles and payloads grow as needed. All tables can be used by several threads at the same time; see [Objects and Threads](#objects-and-threads).
  - `try_spawn(f)` executes closure `f` on a dedicated worker thread and returns `Task[T]`.
  - `join(task)` / `join_value(task)` block until completion and return the result of the closure itself, without a copy.
  - `try_spawn_with(value, f)` gives `value` to `f`, so the task owns it: a connection that the task closes or upgrades to TLS, for example. When the task cannot start, `value` ends. `try_scope_spawn_with(scope, value, f)` is the same for a scope.
  - `try_spawn_named(name, f)` behaves like `try_spawn`, additionally attaching best-effort OS thread names on supported platforms.
  - `try_spawn_with_stack(stack_bytes, f)` behaves like `try_spawn`, for a recursion that needs more than the 8 MiB of a normal task ([sizes and errors](reference/memory.md#running-out-of-stack)).
- Scoped threads:
  - `try_scoped(f)` creates a runtime scope, executes `f(scope)`, and always performs `scope_join_all` + scope close before returning.
  - `try_scope_spawn(scope, f)` ties child task lifecycle to the owning scope.
  - `scope_cancel(scope)` requests cooperative cancellation for all tasks currently tracked by that scope.
- Structured fork-join:
  - `try_scope_spawn` in a loop starts one task per value, and `join` for each task gives the results in that order.
  - `scope_join_all(scope)` waits for all tasks and returns the first error (`Cancelled`, `Panic`, etc.).
- Deadline wrapper:
  - `timeout_task(task, timeout_ms)` waits up to the deadline for completion.
  - On deadline expiry it returns `Err(Timeout)`, and runtime performs `cancel + join` cleanup to avoid leaked/zombie worker threads.
- First-completion race:
  - Each task sends its result to one channel, and `recv_timeout(rx, timeout_ms)` returns the first one.
- Buffered channel creation:
  - `try_buffered_channel`, `try_buffered_channel_u32` and `try_channel` (one place) create bounded buffered channels.
  - Capacity must be positive and within runtime limits.
- How a value goes through a channel:
  - `send[T]` moves the value into the queue of the channel. A value of more than 64 bytes gets a block of its own, and the queue has its address. Storage that the sender keeps using is copied, see [Values that cross threads](reference/memory.md#values-that-cross-threads). Values that are never received are released when the last receiver goes away.
  - `recv[T]`/`try_recv[T]`/`recv_timeout[T]` move the value out of the queue.
  - A value that did not get into the channel ends in the call of `send` or `try_send`.
  - The queue needs memory for the values that wait in it, and not for its whole capacity.
  - `send_bytes`/`try_send_bytes` and `recv_bytes`/`try_recv_bytes`/`recv_bytes_timeout` do the same as the generic functions with `Bytes`.
  - No value goes through JSON. A program that needs JSON text sends a `String` that it made with `std.json`.
- Backpressure when full:
  - `send` blocks while the channel is full.
- Non-blocking channel operations:
  - `try_send` returns `Err(Full)` when buffer is full and `Err(Closed)` when closed.
  - `try_recv` returns `Err(Empty)` when buffer is empty but open, and `Err(Closed)` when closed and drained.
  - A loop that calls one of them again and again keeps a core busy. `send`, `recv` and `recv_timeout` wait without work.
- Typed select helpers:
  - `select2(rx1, rx2, timeout_ms)` returns `SelectResult[A, B]`:
    - `First(a)`: first receiver won.
    - `Second(b)`: second receiver won.
    - `Timeout`: timeout.
    - `Closed`: both channels are closed and empty, or the time was negative.
  - `select2` alternates the order in which it looks at the two channels, to reduce starvation. When both have a value at the start, the first one wins.
  - Both functions try the receivers before waiting. With a zero timeout they only do this first check. Otherwise a send or close on any open channel wakes the waiting thread. It checks the receivers again because another reader may have taken the value. Every round uses the original monotonic deadline.
  - Cancelling a running task does not interrupt the wait. It can still take a value before it ends. No extra thread is started for selection.
  - `select_any(receivers, timeout_ms)` supports fan-in for `N` same-typed receivers and returns `(receiver_index, value)` (`effects { concurrency, env }`).
  - `select_any_u32(receivers, timeout_ms)` is the phase-1 fixed-width wrapper that returns `ConcurrencyIndexU32` indices.
  - `select_any` starts at index zero and rotates its starting index after each wait. A duplicate receiver can win at either index, but only one value is taken. An empty list or all channels closed and drained gives `Closed`. A negative time gives `Timeout`.
  - [Selecting among workers](../examples/io/select_many_receivers.liy) checks each worker's sequence using the returned index.
- Fixed-width phase-1 wrappers:
  - `*_u32` capacity wrappers migrate non-negative queue/capacity arguments to `ConcurrencyCapacityU32`.
  - `select_any_u32` migrates the selection index to `ConcurrencyIndexU32`.
  - `ConcurrencyCountU32` is the type of counters.
  - `arc_strong_count_u32` provides the fixed-width Arc strong-count surface.
  - Legacy `Int` signatures remain available for compatibility/runtime parity.
- Scalar taxonomy artifact for this wave: `docs/maintainer/io-fixed-width-taxonomy-wave2.md`.
- Cancellation:
  - `cancel_task` is cooperative and returns `Ok(true)` when cancellation was requested before completion.
  - `join_task` on a cancelled task returns `Err(Cancelled)`.
  - `scope_cancel` and `timeout_task` cancel through the scope or the task, and the end of a scope waits for all its tasks.
- Panic propagation:
  - A panic in a task writes its message, releases everything that the task owns ([Panics](reference/memory.md#panics)) and ends the task. Joining it returns `Err(Panic)`, and the other tasks go on.
  - `panic.catch` of `std.panic` stops a panic without a task.
  - A lock whose guard a panic ended returns `Err(Panic)` until `clear_panic` or `clear_rwlock_panic`. `IntMutex` and `IntRwLock` have no guard, so nothing marks them.
- Channel shutdown:
  - The last `Sender`, the last `Receiver`, `close_sender` and `close_receiver` close the channel and wake blocked producers/consumers.
  - Blocking receives on empty closed channel return `Err(Closed)`.
- Locking and liveness:
  - `lock_int` uses bounded wait via `timeout_ms` and returns `Err(Timeout)` if lock cannot be acquired.
  - `Mutex[T]` stores typed payloads via concurrency payload slots and exposes updates through `MutexGuard[T]`.
  - `MutexGuard[T].guard_kind` uses typed discriminator `GuardKind` (`MutexGuardKind` or `RwLockWriteGuardKind`) instead of raw sentinel integers.
  - `RwLock[T]` supports concurrent read access and exclusive write access.
  - `lock` and `write_lock` move the value into the guard, and `unlock_guard` moves it back. A guard has one owner: a use after `unlock_guard`, or of the old guard after `guard_set`, is `E1277`. A guard that goes out of scope gives its lock back too. `read_lock` returns a value of its own that shares the storage of the stored one. Nobody changes the value in the lock without `write_lock`, also when it is a `Map` or `Set`.
- Arc shared ownership:
  - `try_arc_new` moves its value behind a handle. `arc_get` returns a value of its own that shares the storage of the stored one, for every size at the same cost. A change of it, also of a `Map` or `Set`, does not reach the other owners: use an `Arc[Mutex[T]]` for that.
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

- `aic_rt_conc_spawn_fn`
- `aic_rt_conc_spawn_fn_named`
- `aic_rt_conc_spawn_fn_stack`
- `aic_rt_conc_join`
- `aic_rt_conc_join_value`
- `aic_rt_conc_join_timeout`
- `aic_rt_conc_cancel`
- `aic_rt_conc_scope_new`
- `aic_rt_conc_scope_spawn_fn`
- `aic_rt_conc_scope_join_all`
- `aic_rt_conc_scope_cancel`
- `aic_rt_conc_scope_close`
- `aic_rt_conc_channel_int`
- `aic_rt_conc_send_value`
- `aic_rt_conc_recv_value`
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
- `aic_rt_conc_payload_store_value`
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
  - `examples/io/worker_pool.liy`
  - `examples/io/generic_channel_types.liy`
- Shared state:
  - `examples/io/mutex_rwlock_shared_state.liy`
  - `examples/io/arc_mutex_shared_ownership.liy`
  - `examples/io/thread_local_isolation.liy`
- Cancellation and select:
  - `examples/io/structured_concurrency.liy`
  - `examples/io/select_multi_channel.liy`
- Misuse diagnostics (expected to fail under `liyana check`):
  - `examples/verify/generic_channel_protocol_invalid.liy` (use after close; `E1277`)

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

- `examples/io/worker_pool.liy`
- `examples/io/mutex_rwlock_shared_state.liy`
- `examples/io/arc_mutex_shared_ownership.liy`
- `examples/io/atomic_counter_vs_mutex.liy`
- `examples/io/thread_local_isolation.liy`
- `examples/io/generic_channel_types.liy`
- `examples/io/structured_concurrency.liy`
- `examples/io/select_multi_channel.liy`
- `examples/io/async_await_submit_bridge.liy`
- `examples/verify/generic_channel_protocol_ok.liy` (`liyana check`)
- `examples/verify/generic_channel_protocol_invalid.liy` (`liyana check`, expected `E1277`)
