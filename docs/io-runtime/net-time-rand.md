# Network, Time And Random APIs

*For users of Liyana.*

This document provides the detailed contract for `std.net`, `std.time` and `std.rand`.

## `std.net` (`effects { net }`)

### Types

```liyana
import std.bytes;

enum NetError {
    NotFound,
    PermissionDenied,
    Refused,
    Timeout,
    AddressInUse,
    InvalidInput,
    Io,
    ConnectionClosed,
    Cancelled,
}

struct UdpPacket {
    from: String,
    payload: Bytes,
}

struct TcpListener {
    pub(crate) handle: Int,
}

struct TcpStream {
    pub(crate) handle: Int,
}

struct UdpSocket {
    pub(crate) handle: Int,
}

enum UnixAccess {
    OnlyUser,
    UserAndGroup,
    Everyone,
}

struct UnixPeer {
    user: Int,
    group: Int,
}

trait TcpSocket[T]; // TcpListener and TcpStream

struct AsyncAcceptOp {
    pub(crate) handle: Int,
}

struct AsyncIntOp {
    pub(crate) handle: Int,
}

struct AsyncStringOp {
    pub(crate) handle: Int,
}

struct AsyncReadySet {
    pub(crate) handle: Int,
}

struct AsyncAcceptSelection {
    index: Int,
    stream: TcpStream,
}

struct AsyncIntSelection {
    index: Int,
    value: Int,
}

struct AsyncStringSelection {
    index: Int,
    payload: Bytes,
}

struct AsyncRuntimePressure {
    active_ops: Int,
    queue_depth: Int,
    op_limit: Int,
    queue_limit: Int,
}
```

### API

```liyana fragment
fn tcp_listen(addr: String) -> Result[TcpListener, NetError] effects { net } capabilities { net }
fn tcp_local_addr[S: TcpSocket](socket: S) -> Result[String, NetError] effects { net }
fn tcp_accept(listener: TcpListener, timeout_ms: Int) -> Result[TcpStream, NetError] effects { net }
fn tcp_connect(addr: String, timeout_ms: Int) -> Result[TcpStream, NetError] effects { net } capabilities { net }
fn unix_listen(path: String, access: UnixAccess) -> Result[TcpListener, NetError] effects { net, fs } capabilities { net, fs }
fn unix_connect(path: String, timeout_ms: Int) -> Result[TcpStream, NetError] effects { net, fs } capabilities { net, fs }
fn unix_peer(stream: TcpStream) -> Result[UnixPeer, NetError] effects { net }
fn tcp_send(stream: TcpStream, payload: Bytes) -> Result[Int, NetError] effects { net }
fn tcp_send_timeout(stream: TcpStream, payload: Bytes, timeout_ms: Int) -> Result[Int, NetError] effects { net }
fn tcp_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net }
fn tcp_close[S: TcpSocket](socket: S) -> Result[Bool, NetError] effects { net }
fn tcp_set_nodelay(stream: TcpStream, enabled: Bool) -> Result[Bool, NetError] effects { net }
fn tcp_get_nodelay(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_set_keepalive(stream: TcpStream, enabled: Bool) -> Result[Bool, NetError] effects { net }
fn tcp_get_keepalive(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_set_keepalive_idle_secs(stream: TcpStream, idle_secs: Int) -> Result[Bool, NetError] effects { net }
fn tcp_get_keepalive_idle_secs(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_set_keepalive_interval_secs(stream: TcpStream, interval_secs: Int) -> Result[Bool, NetError] effects { net }
fn tcp_get_keepalive_interval_secs(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_set_keepalive_count(stream: TcpStream, probe_count: Int) -> Result[Bool, NetError] effects { net }
fn tcp_get_keepalive_count(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_peer_addr(stream: TcpStream) -> Result[String, NetError] effects { net }
fn tcp_shutdown(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_shutdown_read(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_shutdown_write(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_set_send_buffer_size(stream: TcpStream, size_bytes: Int) -> Result[Bool, NetError] effects { net }
fn tcp_get_send_buffer_size(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_set_recv_buffer_size(stream: TcpStream, size_bytes: Int) -> Result[Bool, NetError] effects { net }
fn tcp_get_recv_buffer_size(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_stream_send(stream: TcpStream, payload: Bytes) -> Result[Int, NetError] effects { net }
fn tcp_stream_send_timeout(stream: TcpStream, payload: Bytes, timeout_ms: Int) -> Result[Int, NetError] effects { net }
fn tcp_stream_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net }
fn tcp_stream_recv_exact_deadline(stream: TcpStream, expected_bytes: Int, deadline_ms: Int) -> Result[Bytes, NetError] effects { net, time }
fn tcp_stream_recv_exact(stream: TcpStream, expected_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, time }
fn tcp_recv_secret(stream: TcpStream, expected_bytes: Int, timeout_ms: Int) -> Result[Secret, NetError] effects { net, time }
fn tcp_stream_close(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_stream_set_nodelay(stream: TcpStream, enabled: Bool) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_nodelay(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_stream_set_keepalive(stream: TcpStream, enabled: Bool) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_keepalive(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_stream_set_keepalive_idle_secs(stream: TcpStream, idle_secs: Int) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_keepalive_idle_secs(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_stream_set_keepalive_interval_secs(stream: TcpStream, interval_secs: Int) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_keepalive_interval_secs(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_stream_set_keepalive_count(stream: TcpStream, probe_count: Int) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_keepalive_count(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_stream_peer_addr(stream: TcpStream) -> Result[String, NetError] effects { net }
fn tcp_stream_shutdown(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_stream_shutdown_read(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_stream_shutdown_write(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_stream_set_send_buffer_size(stream: TcpStream, size_bytes: Int) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_send_buffer_size(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_stream_set_recv_buffer_size(stream: TcpStream, size_bytes: Int) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_recv_buffer_size(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn async_accept_submit(listener: TcpListener, timeout_ms: Int) -> Result[AsyncAcceptOp, NetError] effects { net, concurrency }
fn async_wait_accept(op: AsyncAcceptOp, timeout_ms: Int) -> Result[TcpStream, NetError] effects { net, concurrency }
fn async_cancel_accept(op: AsyncAcceptOp) -> Result[Bool, NetError] effects { net, concurrency }
fn async_poll_accept(op: AsyncAcceptOp) -> Result[Option[TcpStream], NetError] effects { net, concurrency }
fn async_wait_many_accept(ops: Vec[AsyncAcceptOp], timeout_ms: Int) -> Result[AsyncAcceptSelection, NetError] effects { net, concurrency, time }
fn async_wait_any_accept(op1: AsyncAcceptOp, op2: AsyncAcceptOp, timeout_ms: Int) -> Result[AsyncAcceptSelection, NetError] effects { net, concurrency, time }
fn async_tcp_send_submit(stream: TcpStream, payload: Bytes) -> Result[AsyncIntOp, NetError] effects { net, concurrency }
fn async_tcp_recv_submit(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[AsyncStringOp, NetError] effects { net, concurrency }
fn async_wait_int(op: AsyncIntOp, timeout_ms: Int) -> Result[Int, NetError] effects { net, concurrency }
fn async_wait_string(op: AsyncStringOp, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, concurrency }
fn async_cancel_int(op: AsyncIntOp) -> Result[Bool, NetError] effects { net, concurrency }
fn async_cancel_string(op: AsyncStringOp) -> Result[Bool, NetError] effects { net, concurrency }
fn async_poll_int(op: AsyncIntOp) -> Result[Option[Int], NetError] effects { net, concurrency }
fn async_poll_string(op: AsyncStringOp) -> Result[Option[Bytes], NetError] effects { net, concurrency }
fn async_wait_many_int(ops: Vec[AsyncIntOp], timeout_ms: Int) -> Result[AsyncIntSelection, NetError] effects { net, concurrency, time }
fn async_wait_many_string(ops: Vec[AsyncStringOp], timeout_ms: Int) -> Result[AsyncStringSelection, NetError] effects { net, concurrency, time }
fn async_wait_any_int(op1: AsyncIntOp, op2: AsyncIntOp, timeout_ms: Int) -> Result[AsyncIntSelection, NetError] effects { net, concurrency, time }
fn async_wait_any_string(op1: AsyncStringOp, op2: AsyncStringOp, timeout_ms: Int) -> Result[AsyncStringSelection, NetError] effects { net, concurrency, time }
fn async_runtime_pressure() -> Result[AsyncRuntimePressure, NetError] effects { net, concurrency } capabilities { concurrency, net }
fn async_runtime_pressure_u32() -> Result[AsyncRuntimePressureU32, NetError] effects { net, concurrency } capabilities { concurrency, net }
fn async_ready_set() -> Result[AsyncReadySet, NetError] effects { net, concurrency }
fn async_ready_add_accept(set: AsyncReadySet, op: AsyncAcceptOp, tag: Int) -> Result[Bool, NetError] effects { net, concurrency }
fn async_ready_add_int(set: AsyncReadySet, op: AsyncIntOp, tag: Int) -> Result[Bool, NetError] effects { net, concurrency }
fn async_ready_add_string(set: AsyncReadySet, op: AsyncStringOp, tag: Int) -> Result[Bool, NetError] effects { net, concurrency }
fn async_ready_next(set: AsyncReadySet, timeout_ms: Int) -> Result[Int, NetError] effects { net, concurrency }
fn async_shutdown() -> Result[Bool, NetError] effects { net, concurrency } capabilities { concurrency, net }
fn async_accept(listener: TcpListener, timeout_ms: Int) -> Result[TcpStream, NetError] effects { net, concurrency }
fn async_tcp_send(stream: TcpStream, payload: Bytes, timeout_ms: Int) -> Result[Int, NetError] effects { net, concurrency }
fn async_tcp_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, concurrency }

fn udp_bind(addr: String) -> Result[UdpSocket, NetError] effects { net } capabilities { net }
fn udp_local_addr(socket: UdpSocket) -> Result[String, NetError] effects { net }
fn udp_send_to(socket: UdpSocket, addr: String, payload: Bytes) -> Result[Int, NetError] effects { net } capabilities { net }
fn udp_recv_from(socket: UdpSocket, max_bytes: Int, timeout_ms: Int) -> Result[UdpPacket, NetError] effects { net }
fn udp_close(socket: UdpSocket) -> Result[Bool, NetError] effects { net }

fn dns_lookup(host: String) -> Result[String, NetError] effects { net } capabilities { net }
fn dns_lookup_all(host: String) -> Result[Vec[String], NetError] effects { net } capabilities { net }
fn dns_reverse(addr: String) -> Result[String, NetError] effects { net } capabilities { net }
```

### Runtime Behavior

- TCP and UDP sockets close with their owner. `tcp_close` and `udp_close` close one early and take it over.
- `async_wait_accept(op, ms)` returns the connection of an async accept as a `TcpStream`. There is no function that makes a socket out of a number.
- Runtime handle ceilings are process-start configurable:
  - `LIYANA_RT_LIMIT_FS_FILES`, `LIYANA_RT_LIMIT_PROC_HANDLES`
  - `LIYANA_RT_LIMIT_NET_HANDLES`, `LIYANA_RT_LIMIT_NET_ASYNC_OPS`, `LIYANA_RT_LIMIT_NET_ASYNC_QUEUE`, `LIYANA_RT_LIMIT_NET_ASYNC_WORKERS`
  - `LIYANA_RT_LIMIT_TLS_HANDLES`, `LIYANA_RT_LIMIT_TLS_ASYNC_OPS`
  - `LIYANA_RT_LIMIT_CONC_TASKS`, `LIYANA_RT_LIMIT_CONC_CHANNELS`, `LIYANA_RT_LIMIT_CONC_MUTEXES`, `LIYANA_RT_LIMIT_CONC_ARCS`
  - files, processes, sockets, TLS streams, tasks, channels, locks and `Arc` values have no fixed limit unless the variable is set.
  - values outside the accepted range fall back to deterministic defaults.
- `tcp_listen` asks for the longest queue of new connections that the system allows. The limit is `net.core.somaxconn` on Linux (4096 since Linux 5.4) and `kern.ipc.somaxconn` on macOS (128). An administrator can raise it, and a listener that starts after that has the longer queue. Connections that do not fit wait at the client and try again, or fail there.
- `unix_listen` and `unix_connect` are for programs on one computer: see [Unix domain sockets](#unix-domain-sockets).
- `timeout_ms` is explicit in accept/connect/recv APIs for liveness control.
- `tcp_send_timeout` and `tcp_stream_send_timeout` enforce timeout-bounded write loops.
- `tcp_recv` reports `ConnectionClosed` on peer EOF/close; `Timeout` remains distinct.
- Every function reports `ConnectionClosed` for a socket that the program closed, and `InvalidInput` for a wrong argument.
- `async_cancel_*` keeps peer-close separate by surfacing `Cancelled` from cancelled waits.
- `dns_lookup_all` returns de-duplicated numeric host addresses in deterministic lexicographic order.
- Protocol clients can pair `dns_lookup_all` with retry/timeout budgets to attempt each address deterministically.
- DNS reverse may legitimately return `NotFound` for unmapped addresses.
- Exact stream reads are deadline-based: `tcp_stream_recv_exact*` keeps reading until `expected_bytes` is met.
- Exact reads take everything or nothing: after a `Timeout`, the bytes that came are still in the stream, and the next call gets the complete data. `examples/io/exact_reads.liy` reads messages that start with their length.
- `tcp_recv_secret` is the exact read for a password, a key or a token. Its result is a `Secret`, and no other copy of the bytes stays in the program: see [ADR 0006](../adr/0006-secrets.md).
- Socket tuning is explicit and typed:
  - `tcp_set/get_nodelay` toggles Nagle behavior.
  - `tcp_set/get_keepalive` toggles keepalive probes.
  - `tcp_set/get_keepalive_idle_secs`, `tcp_set/get_keepalive_interval_secs`, and `tcp_set/get_keepalive_count` tune keepalive probe behavior where supported.
  - `tcp_set/get_send_buffer_size` and `tcp_set/get_recv_buffer_size` tune kernel buffers (read-back may differ from requested size).
  - `tcp_peer_addr` / `tcp_stream_peer_addr` expose remote endpoint identity for telemetry and policy checks.
  - `tcp_shutdown*` / `tcp_stream_shutdown*` expose half-close/full-close controls for protocol flow control.
- Async lifecycle control is explicit and typed:
  - `async_cancel_*` returns whether cancellation was applied.
  - `async_poll_*` maps pending state to `Option::None`.
  - `async_wait_many_*` provides deterministic N-op selection helpers.
  - `async_wait_any_*` remains a compatibility wrapper over `async_wait_many_*`.
  - `async_runtime_pressure` reports active/queued snapshots and configured limits for adaptive submit gating.
  - `async_ready_set` tells which of thousands of operations is over: [Thousands of connections](../async-event-loop.md#thousands-of-connections).
  - One event loop serves all operations. `LIYANA_RT_LIMIT_NET_ASYNC_WORKERS` sets a higher number while keeping the async API surface unchanged.
  - `queue_depth` is always 0, because each operation starts at once.
  - Parallel async accepts allocate stream handles through the synchronized net handle table so each accepted socket has a unique public handle.
- Recommended protocol-client defaults:
  - Request/response clients (PostgreSQL, Redis, RPC) usually start with `tcp_set_nodelay(..., true)`.
  - Long-lived pooled connections usually start with `tcp_set_keepalive(..., true)`.
  - Tune keepalive probes with `tcp_set_keepalive_idle_secs`, `tcp_set_keepalive_interval_secs`, and `tcp_set_keepalive_count` when idle-failure detection latency matters.
  - Start buffer sizing with moderate values (for example `8192`-`65536`) and tune by measured throughput/latency.
  - Set `LIYANA_RT_LIMIT_NET_ASYNC_OPS` when the process must refuse work above a number of in-flight async requests, and `LIYANA_RT_LIMIT_NET_ASYNC_WORKERS` for the amount of cross-core async socket progress you want per process.
- Sustained-load lifecycle verification is CI-gated:
  - `exec_runtime_net_async_lifecycle_sustained_churn_is_leak_free`
  - `exec_runtime_net_async_multi_worker_service_load_is_stable`
  - `exec_runtime_tls_async_lifecycle_sustained_churn_is_leak_free`
  - the lifecycle churn tests catch leak/regression paths under low limits, and the multi-worker service-load test exercises concurrent accept/recv/send flow with `LIYANA_RT_LIMIT_NET_ASYNC_WORKERS=4`.
- Windows service-library contract:
  - Supported and Windows-smoke-backed: TCP loopback and async accept/recv wait/cancel/shutdown client-transport paths.
  - Partial on Windows: UDP/DNS/socket tuning/shutdown/peer-address helpers are implemented in the shared runtime backend, but are not yet covered by Windows CI smoke.
  - Unsupported socket-option paths return `NetError::Io` deterministically; invalid-handle/type misuse remains typed as `NetError::InvalidInput`.
- Socket-control calls on a socket that the program closed return `NetError::ConnectionClosed`. A shutdown of a stream that the peer closed can return it too: that depends on the platform.

### Example

- `examples/io/tcp_echo.liy`
- `examples/io/tcp_socket_tuning.liy`
- `examples/io/async_lifecycle_controls.liy`
- `examples/io/async_net_worker_pool.liy`
- `examples/io/async_wait_many_orchestration.liy`

### Unix domain sockets

Programs on one computer can talk through a file. No port is open, the rights of the file decide who
can connect, and the system tells each side which user is at the other one. So a tool for the
administrator of a server needs no password.

```liyana
import std.bytes;
import std.net;

fn stop_server() -> Result[Int, NetError] effects { fs, net } capabilities { fs, net } {
    let stream = net.unix_connect("/var/run/app/control.sock", 1000)?;
    net.tcp_send(stream, bytes.from_string("stop"))
}
```

- **Streams.** The listener is a `TcpListener` and a connection is a `TcpStream`. So all functions of
  `std.net`, `ByteStream` and `std.tls` take them, with the same rules for times, closes and
  cancelled operations. Only the options of TCP give an error.
- **Rights.** `UnixAccess` says who can connect: `OnlyUser` (`0600`), `UserAndGroup` (`0660`) or
  `Everyone` (`0666`). The `umask` changes nothing, and nobody can connect before the file has its
  rights.
- **The other side.** `unix_peer` returns the numbers of its user and group.
- **Files.** The listener holds a lock on the empty file `<path>.lock`, and its end removes both
  files. A program that was killed leaves them there. The next `unix_listen` gets the lock, sees that
  nobody listens, and replaces them. When a program listens, or when one of the paths is another kind
  of file, it returns `AddressInUse` and changes nothing.
- **Length.** The system takes a path of 103 bytes on macOS and of 107 bytes on Linux. A longer one is
  `InvalidInput`.
- **Capabilities.** `unix_listen` and `unix_connect` need `net` and `fs`: they open a socket, and they
  take a path of any file.

`examples/io/unix_socket.liy` has a server with a control socket.

## `std.time` (`effects { time }`)

### API

```liyana fragment
fn now_ms() -> Int effects { time } capabilities { time }
fn monotonic_ms() -> Int effects { time } capabilities { time }
fn sleep_ms(ms: Int) -> () effects { time } capabilities { time }
fn deadline_after_ms(timeout_ms: Int) -> Int effects { time } capabilities { time }
fn remaining_ms(deadline_ms: Int) -> Int effects { time } capabilities { time }
fn timeout_expired(deadline_ms: Int) -> Bool effects { time } capabilities { time }
fn sleep_until(deadline_ms: Int) -> () effects { time } capabilities { time }
```

### Runtime Behavior

- `now_ms` is wall clock time.
- `monotonic_ms` is monotonic runtime clock for deadlines/timeouts.
- Use `deadline_after_ms` + `remaining_ms` to avoid negative sleeps.
- Deterministic test-mode overrides:
  - `LIYANA_TEST_TIME_MS=<ms>` forces `now_ms()` to the provided millisecond value.
  - `LIYANA_TEST_MODE=1` forces `now_ms()` to `2026-01-01T00:00:00Z` (`1767225600000`) when `LIYANA_TEST_TIME_MS` is unset.

### Example

- `examples/data/time_utils.liy`

## `std.rand` (`effects { rand }`)

### API

```liyana fragment
enum RandError { InvalidInput, Unavailable, Internal }

// Pseudo-random: fast, seedable, reproducible. Not for secrets.
fn seed(seed_value: Int) -> () effects { rand } capabilities { rand }
fn random_int() -> Int effects { rand } capabilities { rand }
fn random_bool() -> Bool effects { rand } capabilities { rand }
fn random_range(min_inclusive: Int, max_exclusive: Int) -> Int effects { rand } capabilities { rand }

// Secure: the operating system's cryptographically secure generator.
fn secure_bytes(count: Int) -> Result[Bytes, RandError] effects { rand } capabilities { rand }
fn secure_int() -> Result[Int, RandError] effects { rand } capabilities { rand }
fn secure_range(min_inclusive: Int, max_exclusive: Int) -> Result[Int, RandError] effects { rand } capabilities { rand }
```

### Secure functions

Use `secure_bytes`, `secure_int` and `secure_range` for keys, nonces, salts,
session tokens and anything an attacker must not predict.

- The source is the operating system: `BCryptGenRandom` on Windows,
  `getrandom` on Linux (`/dev/urandom` on kernels without it), `getentropy` on
  macOS, FreeBSD and OpenBSD, and `/dev/urandom` on other Unix systems.
- They never fall back to the pseudo-random generator. When the source fails
  they return `Err(Unavailable)`.
- They cannot be seeded: `seed`, `LIYANA_TEST_SEED` and `LIYANA_TEST_MODE` do not
  affect them, so their values are not reproducible under `liyana test`.
- `secure_bytes(0)` is empty; a negative count is `Err(InvalidInput)`;
  `Err(Internal)` means the result could not be allocated.
- `secure_int()` is uniform over every `Int` value, negative values included.
- `secure_range(a, b)` is uniform over `[a, b)` with no modulo bias (draws
  from the incomplete last block of 2^64 are rejected); `b <= a` is
  `Err(InvalidInput)`.
- `std.crypto.random_bytes` reads the same source. It returns empty `Bytes` when
  the source fails; use `secure_bytes` to see the error.

### Runtime Behavior (pseudo-random functions)

- Seeded runs are deterministic for reproducible workflows.
- `random_int()` is never negative.
- `random_range(a, b)` can give each value from `a` up to, but without, `b`, also for the widest range, and each one is equally likely. For `b <= a` it returns `a`.
- Use explicit seeds in tests and CI examples.
- Deterministic test-mode overrides:
  - `LIYANA_TEST_SEED=<seed>` forces process-level RNG seed on first random call.
  - `LIYANA_TEST_MODE=1` forces deterministic default seed when `LIYANA_TEST_SEED` is unset.
  - `liyana test` sets deterministic test-mode environment by default (`LIYANA_TEST_MODE=1`, default seed/time when unset).

### Example

- `examples/crypto/secure_token.liy` (secure token and dice roll)
