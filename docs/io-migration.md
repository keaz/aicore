# IO Migration Guide

*For users of Liyana.*

This guide covers migration to the current IO runtime surface in `std.io`, `std.fs`, `std.env`, `std.path`, `std.proc`, `std.net`, `std.time`, and `std.rand`.

## Baseline Step

Capture the current standard-library snapshot before and after migration work:

```bash
cargo run --quiet --bin liyana -- std-compat > docs/std-api-baseline.json
cargo run --quiet --bin liyana -- std-compat --check --baseline docs/std-api-baseline.json
```

## Intrinsic verification gate

Before merging runtime-bound std changes, validate intrinsic declarations:

```bash
cargo run --quiet --bin liyana -- verify-intrinsics std --json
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
- handle APIs: `open_read`, `open_write`, `open_append`, `file_read_line`, `file_write_str`, `file_flush`, `file_close`
- directory/symlink/permissions APIs: `mkdir`, `mkdir_all`, `rmdir`, `list_dir`, `create_symlink`, `read_symlink`, `set_readonly`

Migration action:

- use handle APIs for multi-step file workflows.
- use `list_dir` for the names in one directory, and `walk_dir` for everything below it. Before 0.1.0, `walk_dir` counted only the entries of the directory itself, and its list had no names.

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

- `run_program(program, args)`, `pipe_programs(stages)` and `spawn_program(program, args)`, which use no shell, and the same with `RunOptions` (`run_program_with`, `pipe_programs_with`, `spawn_program_with`)
- `run_with(command, RunOptions)`
- `run_timeout(command, timeout_ms)`
- `pipe_chain(stages)`
- `is_running(handle)`, `current_pid()`

Migration action:

- migrate `run("tool " + text)` and `spawn("tool " + text)` to `run_program("tool", [text])` and `spawn_program("tool", [text])`. The shell can read `text` as a command.
- migrate workflow runners to `run_program_with` and typed `ProcResult` handling.
- keep `run`, `pipe` and `run_with` for a command that is a constant and needs the shell.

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

`IntMutex`, which only holds an `Int`, is deprecated too: use `Mutex[Int]`. `IntChannel`, `spawn_task`, `spawn_group` and `select_first` are not in `std` any more: use `Sender[Int]` and `Receiver[Int]`, `try_spawn` and `try_scoped`. The mapping of all these functions is in [Concurrency runtime](io-concurrency-runtime.md#migration-strategy-legacy---generic).

Migration action:

- replace a check of `handle > 0` with `?`, or with `let Ok(x) = try_... else { ... };`.
- name the type of a channel in the call: `try_buffered_channel::[Int](1)?`.

New error: a `MutexGuard` has one owner. A program that uses a guard after `unlock_guard(guard)` gets `E1277`. Read what you need before the call: `let count = guard.value.len; unlock_guard(guard);`.

Behavior that did not change: a copy of a value on another thread is independent. It costs less now, see [Values that cross threads](reference/memory.md#values-that-cross-threads).

### 8. `std.concurrent`: channels and locks close themselves

A `Sender`, `Receiver`, `Mutex[T]` or `RwLock[T]` now counts its copies, and the last one closes the channel or lock. See [Channels and Locks Close Themselves](io-concurrency-runtime.md#channels-and-locks-close-themselves). Every program still compiles, and a close call by hand is still correct. Three things behave differently:

- **A receiver whose senders are all gone gets `Closed`.** Before, it waited for ever. The same is true for a sender without receivers.
- **Only a copy keeps the object open.** A program that kept the number of a channel has to keep the `Sender` itself, see [section 11](#11-only-std-makes-handles).
- **A guard that goes out of scope gives its lock back.** Before, the lock stayed taken.

`std.concurrent` no longer has the internal function `channel_handle_or_zero`. No program needs it.

### 9. Sockets and processes have one owner

`TcpListener`, `TcpStream`, `UdpSocket` and `ProcHandle` are types now, and each value has one owner, which closes it. Before, `std.net` used `Int` for all sockets and `std.proc` used `UInt32`, and a forgotten close stayed open. See [Ownership of resource handles](reference/memory.md#ownership-of-resource-handles).

| Before | Now |
|---|---|
| `fn serve(listener: Int)`, `fn talk(stream: Int)` | `fn serve(listener: TcpListener)`, `fn talk(stream: TcpStream)`; UDP uses `UdpSocket` |
| `Err(_) => 0` as the handle after a failure | `?`, or `let Ok(l) = tcp_listen(addr) else { return 1; };` |
| `if listener > 0` | handle the `Err`: a `TcpListener` is always a listener |
| `let b = a;`, then both names are used | use one name. `E1277` shows the place where the value moved |
| a socket captured by the closure of a task and used outside too | put it into an `Arc`: `try_arc_new(listener)`, a `try_arc_clone` for the closure, and `arc_get` on each side |
| `for s in streams { tcp_close(s); }` | still correct: the loop takes the streams. Without it, the `Vec` closes them |
| `async_wait_int(op, ms)` returns the accepted connection | `async_wait_accept(op, ms)` returns it as a `TcpStream` |
| `TcpReader { handle: h, ... }`, `reader.handle`, `WriteTcp(h)` | `TcpReader { stream: s, ... }`, `reader.stream`, `WriteTcp(s)`. The reader or writer owns the stream |
| `byte_stream_from_tcp(h)` for every call | call it once and keep the `ByteStream`, which owns the stream |
| `tls_connect(h, host, cfg)`, `tls_upgrade(h, host, cfg)` | the same with a `TcpStream`. The call takes it over, also when the handshake fails |
| `let h: UInt32 = spawn(cmd)?` | `let p = spawn(cmd)?`, a `ProcHandle` |
| `kill(h)`, then `wait(h)` | only `kill(p)`: it takes the handle over |
| `current_pid()` returns a `ProcHandle` | it returns a `UInt32` |
| `proc_handle_from_int`, `proc_handle_to_int` | `proc_pid_from_int` for process numbers. The number of a handle belongs to `std` |

Behavior that changes without an error:

- **A handle that nobody closes is closed at the end of its owner.** A program that kept a connection open by forgetting its handle has to keep the `TcpStream`.
- **A process runs on when its `ProcHandle` goes away,** as before.
- **A write to a TLS peer that has closed the connection** returns `ConnectionClosed`. Before, it could end the program with the signal `SIGPIPE`.
- **`async_accept`, `async_tcp_send`, `async_tcp_recv`, `tls_async_send` and `tls_async_recv` that time out** cancel their operation. Before, the operation stayed, 512 of them stopped all later ones, and data that came later was lost. After a send that timed out, the peer can have a part of the data, as with `tcp_send_timeout`. To wait again, use the `_submit` functions.
- **Files, sockets, TLS streams and processes have no fixed limit.** The variables `LIYANA_RT_LIMIT_FS_FILES`, `LIYANA_RT_LIMIT_PROC_HANDLES`, `LIYANA_RT_LIMIT_NET_HANDLES` and `LIYANA_RT_LIMIT_TLS_HANDLES` still set one.

### 10. Tasks, atomics, thread-locals and async operations end by themselves

`Task[T]`, `AtomicInt`, `AtomicBool` and `ThreadLocal[T]` count their copies as channels and locks do, and the last copy ends the object. See [Tasks, Atomics and Thread-Locals End by Themselves](io-concurrency-runtime.md#tasks-atomics-and-thread-locals-end-by-themselves). Every program still compiles, and joins by hand are still correct. These things behave differently:

- **A task that nobody joins drops its result at its end.** Before, the result and the thread stayed until the program ended. A `spawn(...)` whose result nobody uses is fine now, also in a loop.
- **Only a copy keeps the object.** A program that kept the number of a task or a counter has to keep the value itself, see [section 11](#11-only-std-makes-handles).
- **There can be any number of tasks, scopes, atomics and thread-locals.** Before, at most 128 tasks existed at the same time, also those that were done and not joined. A program that relied on the error `Io` to slow itself down can set `LIYANA_RT_LIMIT_CONC_TASKS=128`.
- **`tl_get` of a thread-local that does not exist** ends the program with a panic: a `requires` clause of `tl_get` is false then. Before, it called itself for ever.
- **`scope_join_all` returns an error once.** A second call returns `Ok(true)` when no other task failed since then.

`AsyncIntOp`, `AsyncStringOp`, `AsyncFsTextOp`, `AsyncFsBytesOp` and `AsyncFsBoolOp` count their copies too. See [Async Operations End by Themselves](io-concurrency-runtime.md#async-operations-end-by-themselves). No function changes. These things behave differently:

- **An operation that nobody waits for ends.** Before, it kept its place and its result until the program ended, and after 512 of them in `std.net` or 256 in `std.tls` every new one failed. A receive or an accept is cancelled with its last copy. A send still goes on to its end.
- **The number of an operation does not keep it.** This program has to change, because the operation ends with the `match`:

  | Before | Now |
  |---|---|
  | `let id = match async_accept_submit(l, 50) { Ok(op) => op.handle, Err(_) => 0 };`, later `async_wait_int(AsyncIntOp { handle: id }, 1000)` | `let Ok(op) = async_accept_submit(l, 50) else { return 1; };`, later `async_wait_accept(op, 1000)` |

- **A future that is dropped while it waits** no longer waits for its operation.
- **A cancelled read of a TLS stream takes no data from it.** Before, data that came at the same moment could be lost. The next `tls_recv` gets it.

### 11. Only `std` makes handles

A program can no longer make a handle out of a number, and it can no longer read or change the number of one (#495). Before, `TcpStream { handle: 3 }` named whatever had the number 3: a program could write to a connection of another part, or use a socket after its close. Now a literal and every use of the field are `E2102`, and the message names the functions that make such a value. This is an error at once, without a time of warnings.

The rule holds for `FileHandle`, the sockets, `TlsServer`, `TlsStream`, `AsyncReadySet`, `ProcHandle`, `ByteBuffer`, `Secret`, `Map`, `Set`, all types of `std.concurrent` with a `handle`, and the async operations. `MutexGuard.value` stays open. A `Vec` keeps `ptr` and `cap` for itself, and `len` can only be read.

`liyana diag apply-fixes main.liy` changes an arm of a `match` in `main` from `Err(_) => TcpStream { handle: 0 }` to `Err(_) => return 1`. The rest needs a decision:

| Before | Now |
|---|---|
| `match open_read(path) { Ok(f) => f, Err(_) => FileHandle { handle: 0 } }` in a function | `let Ok(f) = open_read(path) else { return 1; };`, or return the `Result` with `?` |
| `fn unwrap(r: Result[FileHandle, FsError]) -> FileHandle` with a handle `0` for an error | remove it, and use `let Ok(f) = ... else` in the caller |
| `if stream.handle > 0 { ... }` | not needed: a `TcpStream` always comes from a connection. Keep an `Option[TcpStream]` when there can be none |
| `let id = listener.handle;` and `TcpListener { handle: id }` in a task | an `Arc`: `let shared = try_arc_new(listener)?; let mine = try_arc_clone(shared)?;`, and in the task `let Ok(listener) = arc_get(mine) else { return 0; };` |
| `TcpStream { handle: h }` as a second name, so that several values share one connection | a lock: `conn: Mutex[TcpStream]` in the struct, `let guard = lock(c.conn)?;`, and `guard.value` for the calls of `std.net`. Copies of the struct share the lock, and the last one closes the connection. `tcp_close(guard.value)` closes it early for every copy. For a value without a connection, use `Mutex[Option[TcpStream]]` in place of `TcpStream { handle: 0 }`. See [Share One Connection](agent-recipes/memory-ownership.md#share-one-connection) |
| a closure that captures the stream to keep it open, beside a copy of its number | the same lock. It is the owner, so the closure goes away |
| `ProcHandle { handle: id }` in a task that calls `wait`, and any other call that takes the handle over | send the handle through a channel: `send(tx, process)`, and `recv(rx)` in the task |
| `Sender { handle: tx.handle }`, and the same for a lock, task or pool | a copy: `let other = tx;` |
| `a.handle == b.handle` | give the values a name or an index of your own |
| `let id = async_wait_int(op, ms)?; let conn = tcp_stream(id);` after `async_accept_submit` | `let conn = async_wait_accept(op, ms)?;`. The operation is an `AsyncAcceptOp`, with `async_poll_accept`, `async_cancel_accept`, `async_wait_many_accept` and `async_wait_any_accept` |
| `match await async_accept_submit(l, ms) { Ok(id) => tcp_stream(id), ... }` | `await async_accept_submit(l, ms)` returns the `TcpStream` |
| `tcp_stream(3)` for a socket that the process got from the process that started it | not possible any more. Open the connection in the program |
| `store_payload_for_channel`, `take_payload_for_channel` and the other functions of `std.concurrent` for payload numbers | `send` and `recv`. A payload that was read with another type than it was stored with was a memory error |
| `v.len = 0`, `Vec { ptr: ..., len: ..., cap: ... }` | `vec.clear(v)`, `vec.new_vec()`, `vec.new_vec_with_capacity(n)` |
| `&x.handle` (`E1336`, retired) | `E2102`, as every use of the field |

A folder `std` in a project gives no right to these fields. It is no part of the library, so a module `std.*` in it is an error (`E1314`).

### 12. `TlsConfig` holds certificates and not paths

The fields `ca_cert_path`, `client_cert_path` and `client_key_path` are now `ca_cert_pem`, `client_cert_pem` and `client_key_pem`, and they hold the text of the file (#497). Before, `tls_connect` read these files with only the effect `net`. So a function without the right to use files could find out which files exist, and use a private key.

| Before | Now |
|---|---|
| `ca_cert_path: None()` | `ca_cert_pem: None()` |
| `ca_cert_path: Some("ca.pem")` | `ca_cert_pem: Some(ca)`, after `let ca = fs.read_text("ca.pem")?;` |

The function that reads the file needs `effects { fs }` and `capabilities { fs }`. The function that connects does not. A missing file is now an `FsError` of `read_text`. An old name in a literal (`E1225`) or in a read of the field (`E1228`) says this in its help.

### 13. A TLS client checks the name of the server

With `verify_server: true` and no `server_name`, a client accepted the certificate of every other host, as long as it came from an issuer that the client trusts. So somebody between the client and the server could show a certificate of their own host. This was a security defect. Now the certificate has to name the server, and these programs fail:

| Program | Result now | What to write |
|---|---|---|
| `tls_connect_with_config` or `tls_connect_timeout` with `verify_server: true` and `server_name: None()`, also through `default_tls_config()` | `ServerNameMissing` | `server_name: Some("db.example.com")`, or `tls_connect(stream, "db.example.com", config)` |
| `tls_connect_addr("10.0.0.5:5432", config, ms)` with `server_name: None()`, and the certificate of the server has a host name | `HostnameMismatch` | `server_name: Some("db.example.com")`, the name in the certificate |
| `tls_connect_addr("db:5432", config, ms)` with `server_name: None()`, and the certificate has another name than `db` | `HostnameMismatch` | the same |
| `server_name: Some("10.0.0.5")`, and the certificate has the number only as a DNS entry | `HostnameMismatch` | a certificate with `subjectAltName=IP:10.0.0.5`. Before, this right one was refused |
| `server_name: Some("")` with `verify_server: true` | `ServerNameMissing`, before `ProtocolError` | the name of the server |
| a `match` that names every variant of `TlsError` | an error of the check, `ServerNameMissing` is not handled | an arm for `ServerNameMissing` |

`openssl x509 -in cert.pem -noout -ext subjectAltName` shows the names in a certificate. Programs with `verify_server: false` still connect without a name. They stay open to an attacker between the client and the server. No setting checks the issuer of a certificate and not its name, as `sslmode=verify-ca` of PostgreSQL does. `server_name: None()` did that before.

### 14. HTTP and routing are packages

`std.http`, `std.http_server` and `std.router` are gone (#554). HTTP is one protocol of many, and a router is a library, so both are packages now: [`http`](https://github.com/keaz/aicore-http) and [`routing`](https://github.com/keaz/aicore-routing). An `import` of the old modules is `E2100`, and its help has the address of the package. Add the packages to `liyana.toml`:

```toml
[dependencies]
http = { git = "https://github.com/keaz/aicore-http", tag = "v0.1.0" }
routing = { git = "https://github.com/keaz/aicore-routing", tag = "v0.1.0" }
```

| Before | Now |
|---|---|
| `import std.http_server;` | `import http;` for the messages, `import http.server;` for the server |
| `http_server.listen(addr)`, `http_server.close(l)` | `net.tcp_listen(addr)`, `net.tcp_close(l)` |
| a loop with `accept` and `serve_requests(connection, max_bytes, ms, handler)` | `server.serve(listener, server.default_config(), handler)`. It has a task for each connection. For a stream that the program accepted itself: `server.serve_connection` |
| `max_bytes`, `timeout_ms`, `AIC_RT_LIMIT_HTTP_*` | the fields of `ServerConfig`: `limits.body_bytes`, `limits.head_bytes`, `head_ms`, `body_ms`, `idle_ms` and others |
| `read_request` and `write_response`, `async_read_request`, `async_serve` | `server.serve`, or `server.serve_exchanges` for a handler that reads and writes itself |
| `begin_streaming_response`, `ResponseBodyWriter` | `server.serve_exchanges` with `exchange.start(..)`, `exchange.write(..)` and `exchange.finish()` |
| the reader of a request body in parts | `exchange.read_part(max_bytes)` |
| `request.body` is a `String` | `request.body` is `Bytes`, and `request.text()` is the text or an error |
| `request.query`, a map | `request.query_value(name)`, and `request.query_values()` for all pairs |
| `ResponseView`, `text_response(200, text)`, `json_response(200, text)`, `error_response(500, text)` | `Response`, `http.text(200, text)`, `http.json(200, text)`, `http.text(500, text)` |
| headers in a `Map[String, String]` | `Headers`, which can have several headers with one name: `response.with_header(name, value)` |
| `status: UInt16` | `status: Int` |
| `http.parse_method`, `HttpMethod` | the method is a `String` |
| `http.header`, `http.request`, `http.response` that return a `Result` | `http.request(method, target)` with `with_header` and `with_body`. The client and the server check the message when they send it |
| `new_router()`, `add_route(routes, method, pattern, number)` | `let mut routes: Router[Page] = routing.new_router();`, `routes.add(method, pattern, target)`. The target can have every type |
| `match_route(routes, method, path)` returns `Ok(Some(found))` or `Ok(None)` | `routes.find(method, path)` returns `Matched(target, params)`, `WrongMethod(allowed)` or `NoRoute` |
| `AIC_RT_LIMIT_ROUTER_ROUTES` | `routing.new_router_with_limit(most)` |

Behavior that is different: the server gives each connection a task, it answers a request that it cannot read with a status such as 400, 413 or 431, and it refuses requests that two programs could read in two ways, for example one with `content-length` and `transfer-encoding`.

#### Addresses without `std.url`

`std.url` is gone too (#559). It read the URLs of the web and nothing else: it knew the ports of `http` and `https`, and it accepted a host such as `[zz]` and a path with `%zz`. The client of the package `http` takes the URL as text and checks it.

| Before | Now |
|---|---|
| `url.parse(text)` and `url.net_addr(..)` before a request | `client.get(text, client.default_config())` of the package `http` |
| `url.parse(text)` for another address, such as `db://localhost:5432/notes` | `string.split_first(text, "://")`, and `net.net_parse_host_port(place)` for the host and the port: [`examples/data/address_parts.liy`](../examples/data/address_parts.liy) |
| `url.net_addr(..)` for a listener, such as `tcp://127.0.0.1:0` | the address itself: `net.tcp_listen("127.0.0.1:0")`. `net.net_format_host_port(host, port)` joins the two |
| `url.normalize(..)` | nothing. A program that compares addresses decides which ones are the same |

### 15. Pools and retries are packages

`std` has only what the language needs, what a package cannot do, and types that programs of every kind use ([The Rule](prod-readiness/service-and-p2p-capability-boundary.md#the-rule)). So `std.pool`, `std.retry` and `std.secure_errors` are gone ([#555](https://github.com/keaz/aicore/issues/555)). An import of one of them is `E2100`, and its help says what to do.

| Before | Now |
|---|---|
| `import std.pool;` | `pool = { git = "https://github.com/keaz/aicore-pool", tag = "v0.1.0" }` in `[dependencies]` of `liyana.toml`, and `import pool;` |
| `import std.retry;` | `retry = { git = "https://github.com/keaz/aicore-retry", tag = "v0.1.0" }` and `import retry;` |
| a function with `new_pool` | the same with `time` in `effects` and `capabilities`, because the package measures its limits with a clock |
| a function with `pool_stats` or `close_pool` | the same with `capabilities { concurrency }`, because these functions open a channel |
| a function with `acquire` | the same with `time` in `effects`, and `capabilities { concurrency, time }`, because `acquire` measures its limit with a clock |
| `close_pool` destroys the connections in use too | each of them works until `release` or `discard`, which destroys it then |
| a function with `with_timeout` | the same with `capabilities { time }` |
| `secure_errors.tls_error_info(err).code` and the like | a `match` on the `TlsError`, `CryptoError` or `BufferError`. A program that needs one type for all of them has it as `FlowError` in `examples/io/postgres_tls_scram_reference.liy`. The file `secure-networking-error-contract.v1.json` is gone too. |

The names and the types of the two packages are those of the modules. The file `CHANGELOG.md` of each package lists all differences in the rules.

### 16. Configurations and logs are packages

`std.config` and `std.log` are gone for the same reason ([#556](https://github.com/keaz/aicore/issues/556)), together with the C code for logs in the runtime. An import of one of them is `E2100`, and its help names the package.

| Before | Now |
|---|---|
| `import std.config;` | `config = { git = "https://github.com/keaz/aicore-config", rev = "5fb171a403150a4561fea88cad258336939a5c71" }` in `[dependencies]` of `liyana.toml`, and `import config;`. The functions and the errors are the same, and `load_env_prefix` gives the right names for a prefix with letters such as `ö`. |
| `import std.log;` | `log = { git = "https://github.com/keaz/aicore-log", tag = "v0.1.0" }` and `import log;` |
| `info("text")`, and the same for `debug`, `warn` and `error` | `info(logger, "text")`. The logger is an argument of the function, or a part of a struct that the function has. |
| `log(Info(), "text")` | `log(logger, Info, "text")` |
| `set_level(Warn()); set_json_output(true);` | `let logger = stderr_logger(Warn, Json);` |
| the variables `LIYANA_LOG_LEVEL`, `LIYANA_LOG_JSON` and `LIYANA_TRACE_ID` | `let logger = env_logger();`. The other loggers do not read them. |
| a function that writes a log has `effects { io } capabilities { io }` | `effects { io, time }` without a capability. The function that makes the logger has `capabilities { io, time }`. |

The form of a line is the same, and lines of several tasks still do not mix.

For Liyana, use the `config` revision above until the next package release. It matches
`InvalidInput(_)` in [JSON errors](json-migration.md#an-error-says-where-it-is). The older
`config` tag `v0.1.0` expects that variant to have no value and gives `E1242`. After changing
the dependency, run `liyana lock` and commit the updated `liyana.lock`.

### 17. Writes to a file wait in a buffer

From version 0.2.0 on, `file_write_str` and `io.write_file_stream` keep texts in a buffer of 8 KiB for each open file. Before, each text went to the system at once. [The rules](io-filesystem.md#when-a-write-reaches-the-file) say when the texts reach the file.

What changes for a program:

- **A program that reads its own file** through the path, while the handle for writing is open, can get less text:

  ```liyana fragment
  fs.file_write_str(file, "total 7\n")?;
  let text = fs.read_text("report.txt")?;   // before 0.2.0: with the line. Now: maybe without it
  ```

  Call `fs.file_flush(file)?` between the two, or `fs.file_close(file)?` when nothing else follows. The same holds for `metadata`, `copy`, a second handle, and another program that reads the file.
- **A program that a signal ends**, for example by `kill`, by Ctrl-C or by the `SIGTERM` that stops a service, loses the texts that wait. Before, it lost nothing. A normal end, `exit` and a panic still lose nothing.
- **An error comes later**: from another write, from `file_flush` or from `file_close`.

Migration action:

- Look for each file that is written through a handle and read through its path, and add `fs.file_flush(file)` or `fs.file_close(file)` before the read.
- Call `fs.file_flush(file)` after a text that must not get lost, and in a log that somebody follows.
- Look at the result of `file_close`. A handle that only goes out of scope reports no error.
- Pipes, terminals and devices need no change.

## Diagnostic Migration Map

| Code | Migration meaning | Typical fix |
|---|---|---|
| `E2001` | direct undeclared effect use | declare missing effects on function |
| `E2005` | transitive undeclared effect path | declare effect at call-chain root |
| `E2100` | an import of a module that `std` does not have any more | the help says what to do; see [section 14](#14-http-and-routing-are-packages), [section 15](#15-pools-and-retries-are-packages) and [section 16](#16-configurations-and-logs-are-packages) |
| `E2102` | a literal of a handle type, or a use of a field that belongs to `std` | see [Only `std` makes handles](#11-only-std-makes-handles) |
| `E6001` | deprecated std API usage | move to the replacement API that the help names (`std.time.now_ms`, `std.concurrent.try_spawn`) |
| `E6002` | std API compatibility check failure | update baseline only for intentional additive API changes |

## Example Migration Targets

Use these maintained examples as migration anchors:

- `examples/io/interactive_greeter.liy`
- `examples/io/file_processor.liy`
- `examples/io/log_tee.liy`
- `examples/io/env_config.liy`
- `examples/io/subprocess_pipeline.liy`

## Migration Checklist

1. Align function signatures with `docs/io-api-reference.md`.
2. Add missing effects and re-run typecheck.
3. Add typed `Result` handling for all new fallible APIs.
4. Update examples to compile (`liyana check`) and run where deterministic.
5. Re-run docs/examples checks.
