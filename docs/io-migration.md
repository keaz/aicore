# IO Migration Guide
This guide covers migration to the current IO runtime surface in `std.io`, `std.fs`, `std.env`, `std.path`, `std.proc`, `std.net`, `std.time`, and `std.rand`.

## Baseline Step

Capture the current standard-library snapshot before and after migration work:

```bash
cargo run --quiet --bin aic -- std-compat > docs/std-api-baseline.json
cargo run --quiet --bin aic -- std-compat --check --baseline docs/std-api-baseline.json
```

## Intrinsic verification gate

Before merging runtime-bound std changes, validate intrinsic declarations:

```bash
cargo run --quiet --bin aic -- verify-intrinsics std --json
```

This check fails for missing lowering mappings, signature drift, or unsupported intrinsic ABI metadata.

Guard against reintroducing source-level intrinsic stubs in AGX1 policy modules:

```bash
make intrinsic-placeholder-guard
```


See `docs/intrinsics-runtime-bindings.md` for declaration rules, side-effect boundaries, and troubleshooting examples.

## API Migration Highlights

### 1. `std.io`: richer interactive and stream APIs

Current public APIs include:

- `read_line`, `read_int`, `read_char`, `prompt`
- `eprint_str`, `eprint_int`
- `println_str`, `println_int`, `print_bool`, `println_bool`
- `flush_stdout`, `flush_stderr`

Migration action:

- replace ad hoc input wrappers with direct `Result[..., IoError]` matching.

### 2. `std.fs`: file-handle and bytes APIs

Current additions include:

- bytes APIs: `read_bytes`, `write_bytes`, `append_bytes`
- handle APIs: `open_read`, `open_write`, `open_append`, `file_read_line`, `file_write_str`, `file_close`
- directory/symlink/permissions APIs: `mkdir`, `mkdir_all`, `rmdir`, `list_dir`, `create_symlink`, `read_symlink`, `set_readonly`

Migration action:

- use handle APIs for multi-step file workflows.
- use `list_dir` for concrete entries; use `walk_dir` for count-oriented workflows.

### 3. `std.env`: process metadata and argv/env snapshots

Current additions include:

- `args`, `arg_count`, `arg_at`
- `all_vars`
- `home_dir`, `temp_dir`, `os_name`, `arch`
- `exit`

Migration action:

- move process-boundary config parsing into explicit env helpers.

### 4. `std.proc`: controlled execution APIs

Current additions include:

- `run_with(command, RunOptions)`
- `run_timeout(command, timeout_ms)`
- `pipe_chain(stages)`
- `is_running(handle)`, `current_pid()`

Migration action:

- migrate one-off shell wrappers to `run`/`pipe`.
- migrate workflow runners to `run_with` and typed `ProcOutput` handling.

### 5. `std.time`: parse/format DateTime

Current additions include:

- `parse_rfc3339`, `parse_iso8601`
- `format_rfc3339`, `format_iso8601`

Deprecation:

- `std.time.now` is compatibility API; prefer `std.time.now_ms`.
- deprecated usage emits `E6001` warning.

### 6. `std.net` and platform caveat

Current `std.net` signatures are stable, but runtime support differs by platform.

Migration action:

- when targeting Windows, treat TCP loopback plus async accept/recv wait/cancel/shutdown as the smoke-backed `std.net` subset.
- keep typed fallback branches around UDP/DNS/socket-tuning paths until your library validates them on Windows, and always branch `NetError::Io` separately from `InvalidInput` / `ConnectionClosed`.

### 7. `std.concurrent`: constructors that return a `Result`

A constructor without `try_` returns an object with handle `0` when the runtime has no room for it, and the error shows up later in another call. Each one now has a form that returns the error, and the old form emits `E6001`:

| Old | New |
|---|---|
| `channel()`, `bytes_channel()` | `try_channel::[T]()` |
| `buffered_channel(n)`, `buffered_bytes_channel(n)` | `try_buffered_channel::[T](n)` |
| `buffered_channel_u32(n)`, `buffered_bytes_channel_u32(n)` | `try_buffered_channel_u32::[T](n)` |
| `spawn(f)`, `spawn_named(name, f)` | `try_spawn(f)`, `try_spawn_named(name, f)` |
| `scoped(f)`, `scope_spawn(scope, f)` | `try_scoped(f)`, `try_scope_spawn(scope, f)` |
| `arc_new(v)`, `arc_clone(a)` | `try_arc_new(v)`, `try_arc_clone(a)` |
| `atomic_int(n)`, `atomic_bool(b)` | `try_atomic_int(n)`, `try_atomic_bool(b)` |
| `thread_local(f)` | `try_thread_local(f)` |
| `new_mutex(v)`, `new_rwlock(v)` | `try_new_mutex(v)`, `try_new_rwlock(v)` |

The types that only hold `Int` are deprecated too. `IntChannel` becomes `Sender[Int]` and `Receiver[Int]`, and `IntMutex` becomes `Mutex[Int]`. The mapping of their functions is in [Concurrency runtime](io-concurrency-runtime.md#migration-strategy-legacy---generic).

Migration action:

- replace a check of `handle > 0` with `?`, or with `let Ok(x) = try_... else { ... };`.
- name the type of a channel in the call: `try_buffered_channel::[Int](1)?`.

New error: a `MutexGuard` has one owner. A program that uses a guard after `unlock_guard(guard)` gets `E1277`. Read what you need before the call: `let count = guard.value.len; unlock_guard(guard);`.

Behavior that did not change: a copy of a value on another thread is independent. It costs less now, see [Values that cross threads](reference/memory.md#values-that-cross-threads).

### 8. `std.concurrent`: channels and locks close themselves

A `Sender`, `Receiver`, `Mutex[T]` or `RwLock[T]` now counts its copies, and the last one closes the channel or lock. See [Channels and Locks Close Themselves](io-concurrency-runtime.md#channels-and-locks-close-themselves). Every program still compiles, and a close call by hand is still correct. Three things behave differently:

- **A receiver whose senders are all gone gets `Closed`.** Before, it waited for ever. The same is true for a sender without receivers.
- **An id does not keep the object open.** A program that stores only `tx.handle` and later makes `Sender { handle: id }` from it has to store the `Sender` itself.
- **A guard that goes out of scope gives its lock back.** Before, the lock stayed taken.

`std.pool` no longer has the internal functions `encode_pool_handle`, `pool_request_handle`, `pool_manager_handle`, `pool_acquire_timeout_ms` and `timeout_field_base`, and `std.concurrent` no longer has `channel_handle_or_zero`. No program needs them. `Pool.handle` is an id without other numbers in it.

### 9. Sockets, processes and routers have one owner

`TcpListener`, `TcpStream`, `UdpSocket`, `ProcHandle` and `Router` are types now, and each value has one owner, which closes it. Before, `std.net` used `Int` for all sockets and `std.proc` used `UInt32`, and a forgotten close stayed open. See [Ownership of resource handles](reference/memory.md#ownership-of-resource-handles).

| Before | Now |
|---|---|
| `fn serve(listener: Int)`, `fn talk(stream: Int)` | `fn serve(listener: TcpListener)`, `fn talk(stream: TcpStream)`; UDP uses `UdpSocket` |
| `Err(_) => 0` as the handle after a failure | `?`, `let Ok(l) = tcp_listen(addr) else { ... };`, or `Err(_) => TcpListener { handle: 0 }` |
| `if listener > 0` | `if listener.handle > 0`, or handle the `Err` |
| `let b = a;`, then both names are used | use one name. `E1277` shows the place where the value moved |
| a socket captured by the closure of a task and used outside too | read `let id = listener.handle;` before the closure and use `TcpListener { handle: id }` in it |
| `for s in streams { tcp_close(s); }` | still correct: the loop takes the streams. Without it, the `Vec` closes them |
| `async_wait_int(op, ms)` returns the accepted connection | it still returns an `Int`. Use `tcp_stream(id)` once to make the owner, or `http_server.async_accept_wait(op, ms)`, which returns a `TcpStream` |
| `TcpReader { handle: h, ... }`, `reader.handle`, `WriteTcp(h)` | `TcpReader { stream: s, ... }`, `reader.stream`, `WriteTcp(s)`. The reader or writer owns the stream |
| `byte_stream_from_tcp(h)` for every call | call it once and keep the `ByteStream`, which owns the stream |
| `tls_connect(h, host, cfg)`, `tls_upgrade(h, host, cfg)` | the same with a `TcpStream`. The call takes it over, also when the handshake fails |
| `let h: UInt32 = spawn(cmd)?` | `let p = spawn(cmd)?`, a `ProcHandle` |
| `kill(h)`, then `wait(h)` | only `kill(p)`: it takes the handle over |
| `current_pid()` returns a `ProcHandle` | it returns a `UInt32` |
| `proc_handle_from_int`, `proc_handle_to_int` | `proc_pid_from_int` for process numbers; `p.handle` for the id of a handle |
| `add(router, ...)` in a loop that goes on after an error | `add_route(router, ...)`, which leaves the router with its owner. `add` takes it over and returns it only on success |
| `ResponseBodyWriter { conn: server, ... }` | `ResponseBodyWriter { conn: server.handle, ... }`. The writer does not own the connection |

Behavior that changes without an error:

- **A handle that nobody closes is closed at the end of its owner.** A program that kept a connection open by forgetting its handle has to keep the `TcpStream`.
- **A process runs on when its `ProcHandle` goes away,** as before.
- **A write to a TLS peer that has closed the connection** returns `ConnectionClosed`. Before, it could end the program with the signal `SIGPIPE`.
- **`async_accept`, `async_tcp_send`, `async_tcp_recv`, `tls_async_send` and `tls_async_recv` that time out** cancel their operation. Before, the operation stayed, 512 of them stopped all later ones, and data that came later was lost. After a send that timed out, the peer can have a part of the data, as with `tcp_send_timeout`. To wait again, use the `_submit` functions.
- **Files, sockets, TLS streams, processes, routers and routes have no fixed limit.** The variables `AIC_RT_LIMIT_FS_FILES`, `AIC_RT_LIMIT_PROC_HANDLES`, `AIC_RT_LIMIT_NET_HANDLES` and `AIC_RT_LIMIT_TLS_HANDLES` still set one, and `AIC_RT_LIMIT_ROUTER_ROUTES` sets one for the routes of a router.

### 10. Tasks, atomics, thread-locals, pools and async operations end by themselves

`Task[T]`, `AtomicInt`, `AtomicBool`, `ThreadLocal[T]` and `Pool[T]` count their copies as channels and locks do, and the last copy ends the object. See [Tasks, Atomics and Thread-Locals End by Themselves](io-concurrency-runtime.md#tasks-atomics-and-thread-locals-end-by-themselves). Every program still compiles, and joins and `close_pool` by hand are still correct. These things behave differently:

- **A task that nobody joins drops its result at its end.** Before, the result and the thread stayed until the program ended. A `spawn(...)` whose result nobody uses is fine now, also in a loop.
- **An id does not keep the object.** A program that stores only `task.handle`, `counter.handle` or `pool.handle` and makes the value from it later has to store the value itself. `Task { handle: id }` still works while an owner exists.
- **A pool closes when its last `Pool` goes away.** Before, it stayed open, and its manager ran until the program ended. A function that opens a pool for others has to return the `Pool`.
- **There can be any number of tasks, scopes, atomics and thread-locals.** Before, at most 128 tasks existed at the same time, also those that were done and not joined. A program that relied on the error `Io` to slow itself down can set `AIC_RT_LIMIT_CONC_TASKS=128`.
- **`tl_get` of a thread-local that does not exist** ends the program with a panic. Before, it called itself for ever.
- **`scope_join_all` returns an error once.** A second call returns `Ok(true)` when no other task failed since then.

`AsyncIntOp`, `AsyncStringOp`, `AsyncFsTextOp`, `AsyncFsBytesOp` and `AsyncFsBoolOp` count their copies too. See [Async Operations End by Themselves](io-concurrency-runtime.md#async-operations-end-by-themselves). No function changes. These things behave differently:

- **An operation that nobody waits for ends.** Before, it kept its place and its result until the program ended, and after 512 of them in `std.net` or 256 in `std.tls` every new one failed. A receive or an accept is cancelled with its last copy. A send still goes on to its end.
- **The number of an operation does not keep it.** This program has to change, because the operation ends with the `match`:

  | Before | Now |
  |---|---|
  | `let id = match async_accept_submit(l, 50) { Ok(op) => op.handle, Err(_) => 0 };`, later `async_wait_int(AsyncIntOp { handle: id }, 1000)` | `let op = match async_accept_submit(l, 50) { Ok(op) => op, Err(_) => AsyncIntOp { handle: 0 } };`, later `async_wait_int(op, 1000)` |

- **The numbers of `std.tls` are other ones.** `op.handle` of an operation of `std.tls` has a mark now, so it is 2^61 or more. A program that prints it, stores it or compares it with a fixed number sees the difference. Whether two copies name the same operation is still `a.handle == b.handle`.
- **A future that is dropped while it waits** no longer waits for its operation.
- **A cancelled read of a TLS stream takes no data from it.** Before, data that came at the same moment could be lost. The next `tls_recv` gets it.

## Diagnostic Migration Map

| Code | Migration meaning | Typical fix |
|---|---|---|
| `E2001` | direct undeclared effect use | declare missing effects on function |
| `E2005` | transitive undeclared effect path | declare effect at call-chain root |
| `E6001` | deprecated std API usage | move to the replacement API that the help names (`std.time.now_ms`, `std.concurrent.try_spawn`) |
| `E6002` | std API compatibility check failure | update baseline only for intentional additive API changes |

## Example Migration Targets

Use these maintained examples as migration anchors:

- `examples/io/interactive_greeter.aic`
- `examples/io/file_processor.aic`
- `examples/io/log_tee.aic`
- `examples/io/env_config.aic`
- `examples/io/subprocess_pipeline.aic`

## Migration Checklist

1. Align function signatures with `docs/io-api-reference.md`.
2. Add missing effects and re-run typecheck.
3. Add typed `Result` handling for all new fallible APIs.
4. Update examples to compile (`aic check`) and run where deterministic.
5. Re-run docs/examples checks.
