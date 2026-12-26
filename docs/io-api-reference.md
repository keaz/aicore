# IO API Reference

This file is the agent-facing reference for the current IO runtime surface.
Source of truth is the current repository state in `std/*.aic` and runtime lowering in the Rust code generator (`src/codegen/`, runtime C in `src/codegen/runtime/`).
It includes the direct IO primitives plus the current control-plane modules used by app startup and request dispatch (`std.http_server`, `std.router`, and `std.config`).

The signatures show both clauses. A function with `capabilities { .. }` asks its caller for the same capability. A function that works on a value, such as `file_read_line(file)`, has only the effect ([Capabilities](reference/effects.md#capabilities)).

## Scope

Covered modules:

- `std.io`
- `std.error_context`
- `std.fs`
- `std.env`
- `std.path`
- `std.proc`
- `std.net`
- `std.pool`
- `std.tls`
- `std.time`
- `std.signal`
- `std.rand`
- `std.retry`
- `std.set`
- `std.log`
- `std.buffer`
- `std.crypto`
- `std.config`
- `std.http_server`
- `std.router`

## Wave 5A Numeric Adoption Artifacts

- Human-readable matrix: `docs/numeric-api-adoption-wave5.md`.
- Machine-readable matrix: `docs/numeric-api-adoption-wave5.json`.
- Prior fixed-width scalar baseline: `docs/io-fixed-width-taxonomy-wave2.md`.

## Wave 5D Migration Notes (`#333`)

- Wave 5D example markers: `wave5_migration_buffer_u32`, `wave5_numeric_end_to_end`.
- Canonical verification snippet style uses explicit test-suite selection: `cargo test --locked --test <suite> <case>`.
- Numeric drift + command policy guard reference: `tests/unit_tests.rs` (`unit_wave5d_docs_examples_and_command_policy_markers_are_present`).
- Docs/examples CI wiring guard reference: `tests/agent_recipe_tests.rs` (`wave5d_numeric_docs_examples_and_ci_policy_are_consistent`).

## Effect Taxonomy

Known effects (from `KNOWN_EFFECTS` in `src/effects.rs`):

- `io`
- `fs`
- `net`
- `time`
- `rand`
- `env`
- `proc`
- `concurrency`

A program can add its own with `effect db;` ([Declared effects](reference/effects.md#declared-effects)).

Typechecking enforces direct and transitive effect declarations (`E2001`, `E2005`).

## Runtime Error Mapping

The backend maps runtime status codes to typed error enums in the Rust code generator (`src/codegen/`).

| Module | Status-to-variant mapping |
|---|---|
| `IoError` | `1=EndOfInput`, `2=InvalidInput`, `3=Io` |
| `FsError` | `1=NotFound`, `2=PermissionDenied`, `3=AlreadyExists`, `4=InvalidInput`, `5=Io` |
| `EnvError` | `1=NotFound`, `2=PermissionDenied`, `3=InvalidInput`, `4=Io` |
| `ProcError` | `1=NotFound`, `2=PermissionDenied`, `3=InvalidInput`, `4=Io`, `5=UnknownProcess` |
| `NetError` | `1=NotFound`, `2=PermissionDenied`, `3=Refused`, `4=Timeout`, `5=AddressInUse`, `6=InvalidInput`, `7=Io`, `8=ConnectionClosed` |
| `TlsError` | `1=HandshakeFailed`, `2=CertificateInvalid`, `3=CertificateExpired`, `4=HostnameMismatch`, `5=ProtocolError`, `6=ConnectionClosed`, `7=Io`, `8=Timeout`, `9=Cancelled`, `10=ServerNameMissing` |
| `TimeError` | `1=InvalidFormat`, `2=InvalidDate`, `3=InvalidTime`, `4=InvalidOffset`, `5=InvalidInput`, `6=Internal` |
| `SignalError` | `1=UnsupportedPlatform`, `2=InvalidSignal`, `3=PermissionDenied`, `4=Internal` |
| `BufferError` | `1=Underflow`, `2=Overflow`, `3=InvalidUtf8`, `4=InvalidInput` |
| `CryptoError` | `1=InvalidInput`, `2=UnsupportedAlgorithm`, `3=Internal` |

## `std.io`

```aic fragment
enum IoError {
    EndOfInput,
    InvalidInput,
    Io,
}

struct IoErrorContext {
    error: IoError,
    context: String,
    chain: String,
}

fn print_int(x: Int) -> () effects { io } capabilities { io }
fn print_str(x: String) -> () effects { io } capabilities { io }
fn print_float(x: Float) -> () effects { io } capabilities { io }
fn read_line() -> Result[String, IoError] effects { io } capabilities { io }
fn read_int() -> Result[Int, IoError] effects { io } capabilities { io }
fn read_char() -> Result[String, IoError] effects { io } capabilities { io }
fn prompt(message: String) -> Result[String, IoError] effects { io } capabilities { io }
fn eprint_str(x: String) -> () effects { io } capabilities { io }
fn eprint_int(x: Int) -> () effects { io } capabilities { io }
fn println_str(x: String) -> () effects { io } capabilities { io }
fn println_int(x: Int) -> () effects { io } capabilities { io }
fn print_bool(x: Bool) -> () effects { io } capabilities { io }
fn println_bool(x: Bool) -> () effects { io } capabilities { io }
fn flush_stdout() -> () effects { io } capabilities { io }
fn flush_stderr() -> () effects { io } capabilities { io }
fn stdin_is_terminal() -> Bool effects { io } capabilities { io }
fn stdout_is_terminal() -> Bool effects { io } capabilities { io }
fn stderr_is_terminal() -> Bool effects { io } capabilities { io }
fn panic(message: String) -> () effects { panic }  // aborts; needs no capability

fn from_fs_error(err: FsError) -> IoError
fn from_net_error(err: NetError) -> IoError
fn from_proc_error(err: ProcError) -> IoError
fn from_env_error(err: EnvError) -> IoError

fn from_fs_error_with_context(err: FsError, context: String) -> IoErrorContext
fn from_net_error_with_context(err: NetError, context: String) -> IoErrorContext
fn from_proc_error_with_context(err: ProcError, context: String) -> IoErrorContext
fn from_env_error_with_context(err: EnvError, context: String) -> IoErrorContext
fn io_error(context: IoErrorContext) -> IoError
```

Notes:

- `print_int` and `print_float` end the line, as `println_int` does. `print_str`, `print_bool`, `eprint_str` and `eprint_int` do not.
- `print_float` writes the text of `string.float_to_string`, with `NaN`, `inf` and `-inf` for the special values.
- `prompt` writes the message, flushes stdout, then reads one line.
- `stdin_is_terminal`, `stdout_is_terminal` and `stderr_is_terminal` tell a person at a terminal from a pipe, a file or `/dev/null`, so that a program prints its prompt for a person only. In `aic test` the answer is always `false`, and so it is for input from `install_mock_reader`. For WebAssembly the host answers ([LLVM backend](llvm-backend.md#webassembly-runtime-strategy---target-wasm32)). Line editing and history are not in `std`.
- `read_char` expects a single UTF-8 scalar value from one input line.
- Existing `Result[..., IoError]` APIs are unchanged; context chaining is opt-in via `from_*_error_with_context(...)`.
- Context chain format is append-only and flattened as text (for example: `open config -> fs.NotFound -> io.EndOfInput -> bootstrap`).
- Reader/writer coverage is broader than the top-level print/read helpers: `Reader`, `Writer`, `MockReader`, `MockWriter`, `TcpReader`, `file_reader`, `file_writer`, `file_appender`, `tcp_connect_reader`, `tcp_connect_writer`, `read_stream`, `read_stream_optional`, `write_stream`, `flush_stream`, `close_reader`, `close_writer`, and `stream_copy` are part of the current surface.
- The mock APIs are intended for deterministic tests and agent fixtures, while `stream_copy` is the stable adapter for reader-to-writer piping. It copies all of the input, with its line ends.

## `std.error_context`

```aic fragment
struct ErrorContext[E] {
    error: E,
    context: String,
    chain: String,
}

fn new_error_context[E](error: E, context: String) -> ErrorContext[E]
fn with_context[E](ctx: ErrorContext[E], context: String) -> ErrorContext[E]
fn with_context_error[E](error: E, context: String) -> ErrorContext[E]
fn with_cause[E](error: E, context: String, cause: String) -> ErrorContext[E]
fn with_cause_context[E](ctx: ErrorContext[E], cause: String) -> ErrorContext[E]
fn error_value[E](ctx: ErrorContext[E]) -> E
fn error_chain[E](ctx: ErrorContext[E]) -> String
```

## `std.fs`

```aic fragment
enum FsError {
    NotFound,
    PermissionDenied,
    AlreadyExists,
    InvalidInput,
    Timeout,
    Cancelled,
    Io,
}

struct FsMetadata {
    is_file: Bool,
    is_dir: Bool,
    size: Int,
}

struct FileHandle {
    pub(crate) handle: Int,
}

fn exists(path: String) -> Bool effects { fs } capabilities { fs }
fn read_text(path: String) -> Result[String, FsError] effects { fs } capabilities { fs }
fn write_text(path: String, content: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn append_text(path: String, content: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn copy(from_path: String, to_path: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn move(from_path: String, to_path: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn delete(path: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn metadata(path: String) -> Result[FsMetadata, FsError] effects { fs } capabilities { fs }
fn walk_dir(path: String) -> Result[Vec[String], FsError] effects { fs } capabilities { fs }
fn temp_file(prefix: String) -> Result[String, FsError] effects { fs } capabilities { fs }
fn temp_dir(prefix: String) -> Result[String, FsError] effects { fs } capabilities { fs }
fn read_bytes(path: String) -> Result[Bytes, FsError] effects { fs } capabilities { fs }
fn write_bytes(path: String, content: Bytes) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn append_bytes(path: String, content: Bytes) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn open_read(path: String) -> Result[FileHandle, FsError] effects { fs } capabilities { fs }
fn open_write(path: String) -> Result[FileHandle, FsError] effects { fs } capabilities { fs }
fn open_append(path: String) -> Result[FileHandle, FsError] effects { fs } capabilities { fs }
fn file_read_line(file: FileHandle) -> Result[Option[String], FsError] effects { fs }
fn file_write_str(file: FileHandle, content: String) -> Result[Bool, FsError] effects { fs }
fn file_close(file: FileHandle) -> Result[Bool, FsError] effects { fs }
fn mkdir(path: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn mkdir_all(path: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn rmdir(path: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn list_dir(path: String) -> Result[Vec[String], FsError] effects { fs } capabilities { fs }
fn create_symlink(target_path: String, link_path: String) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn read_symlink(path: String) -> Result[String, FsError] effects { fs } capabilities { fs }
fn set_readonly(path: String, readonly: Bool) -> Result[Bool, FsError] effects { fs } capabilities { fs }
fn open_dir(path: String) -> Result[Dir, FsError] effects { fs } capabilities { fs }
fn scratch_dir() -> Result[Dir, FsError] effects { fs }
```

Notes:

- File-handle table capacity is bounded (`1024` runtime slots).
- `read_bytes` / `write_bytes` / `append_bytes` are the binary-oriented boundary APIs.
- `open_*` and `file_*` are the current handle lifecycle APIs; always pair `open_*` with `file_close`.
- `walk_dir` currently exposes count-only `Vec` payload semantics in codegen; use `vec_len(...)` as the stable operation.
- `list_dir` returns concrete directory entry strings.
- `temp_file` and `temp_dir` return absolute paths.
- `create_symlink`, `read_symlink`, and `set_readonly` expose platform-sensitive path metadata controls explicitly.
- `Dir` and `ReadDir` reach only the files below one directory, and a name that leads out gives `PermissionDenied`. [One directory only](io-filesystem.md#one-directory-only) lists their methods.
- Windows caveats:
  - `create_symlink` may fail with privilege-related errors.
  - `read_symlink` currently returns `FsError::Io`.

## `std.env`

```aic fragment
enum EnvError {
    NotFound,
    PermissionDenied,
    InvalidInput,
    Io,
}

struct EnvEntry {
    key: String,
    value: String,
}

fn get(key: String) -> Result[String, EnvError] effects { env } capabilities { env }
fn set(key: String, value: String) -> Result[Bool, EnvError] effects { env } capabilities { env }
fn remove(key: String) -> Result[Bool, EnvError] effects { env } capabilities { env }
fn cwd() -> Result[String, EnvError] effects { env, fs } capabilities { env, fs }
fn set_cwd(path: String) -> Result[Bool, EnvError] effects { env, fs } capabilities { env, fs }
fn args() -> Vec[String] effects { env } capabilities { env }
fn arg_count() -> Int effects { env } capabilities { env }
fn arg_at(index: Int) -> Option[String] effects { env } capabilities { env }
fn exit(code: Int32) -> () effects { env } capabilities { env }
fn all_vars() -> Vec[EnvEntry] effects { env } capabilities { env }
fn home_dir() -> Result[String, EnvError] effects { env, fs } capabilities { env, fs }
fn temp_dir() -> Result[String, EnvError] effects { env, fs } capabilities { env, fs }
fn os_name() -> String effects { env } capabilities { env }
fn arch() -> String effects { env } capabilities { env }
```

Notes:

- Invalid variable names (empty or containing `=`) map to `EnvError::InvalidInput`.
- `args` and `all_vars` return snapshots of process state at call time.
- `home_dir`, `temp_dir`, `os_name`, and `arch` are the stable metadata helpers used by config/bootstrap code.

## `std.http_server`, `std.router`, and `std.config`

These modules are part of the current IO-adjacent surface and are used by server startup, request dispatch, and configuration loading flows.

```aic fragment
// std.http_server
fn listen(addr: String) -> Result[TcpListener, ServerError] effects { net } capabilities { net }
fn accept(listener: TcpListener, timeout_ms: Int) -> Result[TcpStream, ServerError] effects { net }
fn read_request(conn: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Request, ServerError] effects { net }
fn write_response(conn: TcpStream, response: ResponseView) -> Result[Int, ServerError] effects { net }
fn serve_requests[effect E](conn: TcpStream, max_bytes: Int, timeout_ms: Int, handler: Fn(Request) -> ResponseView effects { panic, E }) -> Result[Int, ServerError] effects { net, E }
fn close[S: TcpSocket](socket: S) -> Result[Bool, ServerError] effects { net }
fn response(status: UInt16, headers: Map[String, String], body: String) -> ResponseView
fn text_response(status: UInt16, body: String) -> ResponseView
fn json_response(status: UInt16, body: String) -> ResponseView
fn header(resp: ResponseView, name: String) -> Option[String]

// std.router
fn new_router() -> Result[Router, RouterError]
fn add(router: Router, method: String, pattern: String, route_id: Int) -> Result[Router, RouterError]
fn add_route(router: Router, method: String, pattern: String, route_id: Int) -> Result[Bool, RouterError]
fn match_route(router: Router, method: String, path: String) -> Result[Option[RouteMatch], RouterError]

// std.config
fn load_json(path: String) -> Result[Map[String, String], ConfigError] effects { fs } capabilities { fs }
fn load_env_prefix(prefix: String) -> Map[String, String] effects { env } capabilities { env }
fn get_or_default(config: Map[String, String], key: String, fallback: String) -> String
fn require(config: Map[String, String], key: String) -> Result[String, ConfigError]
```

Notes:

- `std.http_server` stays synchronous; it is the transport-side companion to `std.http`.
- `read_request` takes one request from the connection. Bytes that come after it stay for the next read, whether that is `read_request`, `tcp_recv` or an async read. Only `content-length` or `transfer-encoding: chunked` gives a request a body, so bytes after a request without them are not its body. Empty lines before a request do not count. When an HTTP/1.1 client asks with `expect: 100-continue` before it sends the body, `read_request` answers `100 Continue`, except when the body is too long.
- `write_response` sends no body for the answer to a `HEAD` request and for status 1xx, 204 and 304, because a client reads such a body as the next answer.
- `serve_requests` answers the requests of one connection and returns how many. It ends with `Ok` when the client closes the connection between two requests, when no request begins for `timeout_ms`, or after the last answer. A panic in `handler` gives status 500 with an empty body and ends the connection, not the program ([Going on after a panic](reference/memory.md#going-on-after-a-panic)).
- The last answer of `serve_requests` has `connection: close`. An answer is the last one when the request or the handler says `connection: close`, after a panic, and for HTTP/1.0 without `connection: keep-alive`.
- `serve_requests` returns `Err` for a request that it cannot read or answer: `ConnectionClosed` or `Timeout` when the request ends or stops after its first byte. That request got no answer, and the caller still has the connection.
- `timeout_ms` of `serve_requests` is the limit for the wait between two requests, and again for each request from its first byte on. Inside of a request the client also may not stop for longer than `AIC_RT_LIMIT_HTTP_READ_IDLE_MS` (1000 by default); this limit of the runtime counts for `read_request`, too.
- `std.router` provides deterministic route registration and matching for request dispatch. `add` takes the router over and returns it; when it fails, the router is gone. `add_route` leaves the router with its owner, so a program can go on after a refused route. The number of routers and routes has no fixed limit.
- `std.config` composes `std.fs`, `std.json`, and `std.env` for startup config loading without pretending to be a network API.
- `std.map` takes every key type with `Hash` and `Eq` and every value type that is data. See [Maps and Sets](reference/maps-and-sets.md).

## `std.set`

```aic fragment
struct Set[T] {
    items: Map[T, Int],
}

fn new_set[T]() -> Set[T]
fn add[T](s: Set[T], value: T) -> Set[T]
fn has[T](s: Set[T], value: T) -> Bool
fn discard[T](s: Set[T], value: T) -> Set[T]
fn set_size[T](s: Set[T]) -> Int
fn to_vec[T](s: Set[T]) -> Vec[T]
fn union[T](left: Set[T], right: Set[T]) -> Set[T]
fn intersection[T](left: Set[T], right: Set[T]) -> Set[T]
fn difference[T](left: Set[T], right: Set[T]) -> Set[T]
```

Notes:

- `add`/`has`/`discard` are the supported mutator/query APIs.
- `to_vec` is deterministic: ascending members when the type has `Ord`, the order in which they came otherwise. See [Maps and Sets](reference/maps-and-sets.md#order).
- A member type needs `Hash` and `Eq`, like the key of a `Map`; other types fail `aic check` with `E1361`.

## `std.log`

```aic fragment
enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

fn log(level: LogLevel, message: String) -> () effects { io } capabilities { io }
fn debug(message: String) -> () effects { io } capabilities { io }
fn info(message: String) -> () effects { io } capabilities { io }
fn warn(message: String) -> () effects { io } capabilities { io }
fn error(message: String) -> () effects { io } capabilities { io }
fn set_level(level: LogLevel) -> () effects { io } capabilities { io }
fn set_json_output(enabled: Bool) -> () effects { io } capabilities { io }
```

Notes:

- Default runtime level is `Info`; `Debug` is filtered until level is lowered.
- `set_json_output(true)` switches stderr output to JSON lines with `level`, `msg`, `ts`, and `trace_id`.
- `AIC_LOG_LEVEL` and `AIC_LOG_JSON` environment variables are read at runtime startup and can be overridden by API calls.

## `std.path`

```aic fragment
fn join(left: String, right: String) -> String
fn basename(path: String) -> String
fn dirname(path: String) -> String
fn extension(path: String) -> String
fn is_abs(path: String) -> Bool
```

Notes:

- Path helpers are pure (no effects).
- `join` returns `right` directly when `right` is absolute.

## `std.proc`

```aic fragment
enum ProcError {
    NotFound,
    PermissionDenied,
    InvalidInput,
    Io,
    UnknownProcess,
}

struct ProcHandle { pub(crate) handle: Int }
type ProcExitStatus = Int32

struct ProcResult {
    status: ProcExitStatus,
    stdout: String,
    stderr: String,
}

struct RunOptions {
    stdin: String,
    cwd: String,
    env: Vec[String],
    timeout_ms: Int,
}

fn spawn(command: String) -> Result[ProcHandle, ProcError] effects { proc, env } capabilities { env, proc }
fn wait(handle: ProcHandle) -> Result[ProcExitStatus, ProcError] effects { proc }
fn kill(handle: ProcHandle) -> Result[Bool, ProcError] effects { proc }
fn run(command: String) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
fn pipe(left: String, right: String) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
fn run_with(command: String, options: RunOptions) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
fn is_running(handle: ProcHandle) -> Result[Bool, ProcError] effects { proc }
fn current_pid() -> Result[UInt32, ProcError] effects { proc } capabilities { proc }
fn run_timeout(command: String, timeout_ms: Int) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
fn pipe_chain(stages: Vec[String]) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { env, proc }
```

Notes:

- `run`/`pipe` success is about launch/execution plumbing; check `ProcResult.status` for command exit status.
- Public wrappers validate runtime `Int` values at boundary conversion points (`UInt32` process numbers and `Int32` exit status).
- `spawn` returns the owner of the process. `wait` and `kill` take it over. When it goes away without them, the process runs on.
- The number of running processes has no fixed limit of the runtime.
- Windows caveats:
  - Process APIs are available on Windows, but `spawn`, `run`, `run_with`, `run_timeout`, `pipe`, and `pipe_chain` can still surface `ProcError::Io` for backend/runtime failures.
  - `wait`, `kill`, and `is_running` can surface `ProcError::UnknownProcess` when the handle is not valid on the current host.
  - `run_with` environment overrides currently reject entries containing `"` or line breaks with `ProcError::InvalidInput`.
  - Command behavior follows `cmd.exe /C` semantics for shell syntax and exit-status propagation.

## `std.signal`

```aic fragment
enum Signal {
    SigInt,
    SigTerm,
    SigHup,
}

enum SignalError {
    UnsupportedPlatform,
    InvalidSignal,
    PermissionDenied,
    Internal,
}

fn register(signal: Signal) -> Result[Bool, SignalError] effects { proc } capabilities { proc }
fn register_shutdown_handlers() -> Result[Bool, SignalError] effects { proc } capabilities { proc }
fn wait_for_signal() -> Result[Signal, SignalError] effects { proc } capabilities { proc }
```

Notes:

- Runtime support is implemented for Linux/macOS only and handles `SIGINT`, `SIGTERM`, and `SIGHUP`.
- Windows and other non-Linux/macOS targets return `SignalError::UnsupportedPlatform`.
- `wait_for_signal` blocks until one of the registered signals arrives.

## `std.net`

```aic fragment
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

struct AsyncRuntimePressureU32 {
    active_ops: QueueDepthU32,
    queue_depth: QueueDepthU32,
    op_limit: RuntimeLimitU32,
    queue_limit: RuntimeLimitU32,
}

fn tcp_listen(addr: String) -> Result[TcpListener, NetError] effects { net } capabilities { net }
fn tcp_local_addr[S: TcpSocket](socket: S) -> Result[String, NetError] effects { net }
fn tcp_accept(listener: TcpListener, timeout_ms: Int) -> Result[TcpStream, NetError] effects { net }
fn tcp_connect(addr: String, timeout_ms: Int) -> Result[TcpStream, NetError] effects { net } capabilities { net }
fn tcp_send(stream: TcpStream, payload: Bytes) -> Result[Int, NetError] effects { net }
fn tcp_send_timeout(stream: TcpStream, payload: Bytes, timeout_ms: Int) -> Result[Int, NetError] effects { net }
fn tcp_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net }
fn tcp_recv_u32(stream: TcpStream, max_bytes: ByteCountU32, timeout_ms: Int) -> Result[Bytes, NetError] effects { net }
fn tcp_close[S: TcpSocket](socket: S) -> Result[Bool, NetError] effects { net }
fn tcp_set_nodelay(stream: TcpStream, enabled: Bool) -> Result[Bool, NetError] effects { net }
fn tcp_get_nodelay(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_set_keepalive(stream: TcpStream, enabled: Bool) -> Result[Bool, NetError] effects { net }
fn tcp_get_keepalive(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_set_keepalive_idle_secs(stream: TcpStream, idle_secs: Int) -> Result[Bool, NetError] effects { net }
fn tcp_set_keepalive_idle_secs_u32(stream: TcpStream, idle_secs: UInt32) -> Result[Bool, NetError] effects { net }
fn tcp_get_keepalive_idle_secs(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_get_keepalive_idle_secs_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }
fn tcp_set_keepalive_interval_secs(stream: TcpStream, interval_secs: Int) -> Result[Bool, NetError] effects { net }
fn tcp_set_keepalive_interval_secs_u32(stream: TcpStream, interval_secs: UInt32) -> Result[Bool, NetError] effects { net }
fn tcp_get_keepalive_interval_secs(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_get_keepalive_interval_secs_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }
fn tcp_set_keepalive_count(stream: TcpStream, probe_count: Int) -> Result[Bool, NetError] effects { net }
fn tcp_set_keepalive_count_u32(stream: TcpStream, probe_count: UInt32) -> Result[Bool, NetError] effects { net }
fn tcp_get_keepalive_count(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_get_keepalive_count_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }
fn tcp_peer_addr(stream: TcpStream) -> Result[String, NetError] effects { net }
fn tcp_shutdown(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_shutdown_read(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_shutdown_write(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_set_send_buffer_size(stream: TcpStream, size_bytes: Int) -> Result[Bool, NetError] effects { net }
fn tcp_set_send_buffer_size_u32(stream: TcpStream, size_bytes: ByteCountU32) -> Result[Bool, NetError] effects { net }
fn tcp_get_send_buffer_size(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_get_send_buffer_size_u32(stream: TcpStream) -> Result[ByteCountU32, NetError] effects { net }
fn tcp_set_recv_buffer_size(stream: TcpStream, size_bytes: Int) -> Result[Bool, NetError] effects { net }
fn tcp_set_recv_buffer_size_u32(stream: TcpStream, size_bytes: ByteCountU32) -> Result[Bool, NetError] effects { net }
fn tcp_get_recv_buffer_size(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_get_recv_buffer_size_u32(stream: TcpStream) -> Result[ByteCountU32, NetError] effects { net }
fn tcp_stream_send(stream: TcpStream, payload: Bytes) -> Result[Int, NetError] effects { net }
fn tcp_stream_send_timeout(stream: TcpStream, payload: Bytes, timeout_ms: Int) -> Result[Int, NetError] effects { net }
fn tcp_stream_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net }
fn tcp_stream_recv_u32(stream: TcpStream, max_bytes: ByteCountU32, timeout_ms: Int) -> Result[Bytes, NetError] effects { net }
fn tcp_stream_frame_len_be_u32(header: Bytes) -> Result[FrameLengthU32, NetError]
fn tcp_stream_recv_exact_deadline(stream: TcpStream, expected_bytes: Int, deadline_ms: Int) -> Result[Bytes, NetError] effects { net, time }
fn tcp_stream_recv_exact_deadline_u32(stream: TcpStream, expected_bytes: ByteCountU32, deadline_ms: Int) -> Result[Bytes, NetError] effects { net, time }
fn tcp_stream_recv_exact(stream: TcpStream, expected_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, time }
fn tcp_stream_recv_exact_u32(stream: TcpStream, expected_bytes: ByteCountU32, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, time }
fn tcp_stream_recv_framed_deadline(stream: TcpStream, max_frame_bytes: Int, deadline_ms: Int) -> Result[Bytes, NetError] effects { net, time }
fn tcp_stream_recv_framed_deadline_u32(stream: TcpStream, max_frame_bytes: FrameLengthU32, deadline_ms: Int) -> Result[Bytes, NetError] effects { net, time }
fn tcp_stream_recv_framed(stream: TcpStream, max_frame_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, time }
fn tcp_stream_recv_framed_u32(stream: TcpStream, max_frame_bytes: FrameLengthU32, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, time }
fn tcp_stream_close(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_stream_set_nodelay(stream: TcpStream, enabled: Bool) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_nodelay(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_stream_set_keepalive(stream: TcpStream, enabled: Bool) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_keepalive(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_stream_set_keepalive_idle_secs(stream: TcpStream, idle_secs: Int) -> Result[Bool, NetError] effects { net }
fn tcp_stream_set_keepalive_idle_secs_u32(stream: TcpStream, idle_secs: UInt32) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_keepalive_idle_secs(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_stream_get_keepalive_idle_secs_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }
fn tcp_stream_set_keepalive_interval_secs(stream: TcpStream, interval_secs: Int) -> Result[Bool, NetError] effects { net }
fn tcp_stream_set_keepalive_interval_secs_u32(stream: TcpStream, interval_secs: UInt32) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_keepalive_interval_secs(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_stream_get_keepalive_interval_secs_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }
fn tcp_stream_set_keepalive_count(stream: TcpStream, probe_count: Int) -> Result[Bool, NetError] effects { net }
fn tcp_stream_set_keepalive_count_u32(stream: TcpStream, probe_count: UInt32) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_keepalive_count(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_stream_get_keepalive_count_u32(stream: TcpStream) -> Result[UInt32, NetError] effects { net }
fn tcp_stream_peer_addr(stream: TcpStream) -> Result[String, NetError] effects { net }
fn tcp_stream_shutdown(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_stream_shutdown_read(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_stream_shutdown_write(stream: TcpStream) -> Result[Bool, NetError] effects { net }
fn tcp_stream_set_send_buffer_size(stream: TcpStream, size_bytes: Int) -> Result[Bool, NetError] effects { net }
fn tcp_stream_set_send_buffer_size_u32(stream: TcpStream, size_bytes: ByteCountU32) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_send_buffer_size(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_stream_get_send_buffer_size_u32(stream: TcpStream) -> Result[ByteCountU32, NetError] effects { net }
fn tcp_stream_set_recv_buffer_size(stream: TcpStream, size_bytes: Int) -> Result[Bool, NetError] effects { net }
fn tcp_stream_set_recv_buffer_size_u32(stream: TcpStream, size_bytes: ByteCountU32) -> Result[Bool, NetError] effects { net }
fn tcp_stream_get_recv_buffer_size(stream: TcpStream) -> Result[Int, NetError] effects { net }
fn tcp_stream_get_recv_buffer_size_u32(stream: TcpStream) -> Result[ByteCountU32, NetError] effects { net }
fn async_accept_submit(listener: TcpListener, timeout_ms: Int) -> Result[AsyncAcceptOp, NetError] effects { net, concurrency }
fn async_wait_accept(op: AsyncAcceptOp, timeout_ms: Int) -> Result[TcpStream, NetError] effects { net, concurrency }
fn async_cancel_accept(op: AsyncAcceptOp) -> Result[Bool, NetError] effects { net, concurrency }
fn async_poll_accept(op: AsyncAcceptOp) -> Result[Option[TcpStream], NetError] effects { net, concurrency }
fn async_wait_many_accept(ops: Vec[AsyncAcceptOp], timeout_ms: Int) -> Result[AsyncAcceptSelection, NetError] effects { net, concurrency, time }
fn async_wait_any_accept(op1: AsyncAcceptOp, op2: AsyncAcceptOp, timeout_ms: Int) -> Result[AsyncAcceptSelection, NetError] effects { net, concurrency, time }
fn async_tcp_send_submit(stream: TcpStream, payload: Bytes) -> Result[AsyncIntOp, NetError] effects { net, concurrency }
fn async_tcp_recv_submit(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[AsyncStringOp, NetError] effects { net, concurrency }
fn async_tcp_recv_submit_u32(stream: TcpStream, max_bytes: ByteCountU32, timeout_ms: Int) -> Result[AsyncStringOp, NetError] effects { net, concurrency }
fn async_wait_int(op: AsyncIntOp, timeout_ms: Int) -> Result[Int, NetError] effects { net, concurrency }
fn async_wait_string(op: AsyncStringOp, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, concurrency }
fn async_cancel_int(op: AsyncIntOp) -> Result[Bool, NetError] effects { net, concurrency }
fn async_cancel_string(op: AsyncStringOp) -> Result[Bool, NetError] effects { net, concurrency }
fn async_poll_int(op: AsyncIntOp) -> Result[Option[Int], NetError] effects { net, concurrency }
fn async_poll_string(op: AsyncStringOp) -> Result[Option[Bytes], NetError] effects { net, concurrency }
fn async_wait_many_int(ops: Vec[AsyncIntOp], timeout_ms: Int) -> Result[AsyncIntSelection, NetError] effects { net, concurrency, time }
fn async_wait_many_int_u32(ops: Vec[AsyncIntOp], timeout_ms: Int) -> Result[AsyncIntSelectionU32, NetError] effects { net, concurrency, time }
fn async_wait_many_string(ops: Vec[AsyncStringOp], timeout_ms: Int) -> Result[AsyncStringSelection, NetError] effects { net, concurrency, time }
fn async_wait_many_string_u32(ops: Vec[AsyncStringOp], timeout_ms: Int) -> Result[AsyncStringSelectionU32, NetError] effects { net, concurrency, time }
fn async_wait_any_int(op1: AsyncIntOp, op2: AsyncIntOp, timeout_ms: Int) -> Result[AsyncIntSelection, NetError] effects { net, concurrency, time }
fn async_wait_any_int_u32(op1: AsyncIntOp, op2: AsyncIntOp, timeout_ms: Int) -> Result[AsyncIntSelectionU32, NetError] effects { net, concurrency, time }
fn async_wait_any_string(op1: AsyncStringOp, op2: AsyncStringOp, timeout_ms: Int) -> Result[AsyncStringSelection, NetError] effects { net, concurrency, time }
fn async_wait_any_string_u32(op1: AsyncStringOp, op2: AsyncStringOp, timeout_ms: Int) -> Result[AsyncStringSelectionU32, NetError] effects { net, concurrency, time }
fn async_runtime_pressure() -> Result[AsyncRuntimePressure, NetError] effects { net, concurrency } capabilities { concurrency, net }
fn async_runtime_pressure_u32() -> Result[AsyncRuntimePressureU32, NetError] effects { net, concurrency } capabilities { concurrency, net }
fn async_shutdown() -> Result[Bool, NetError] effects { net, concurrency } capabilities { concurrency, net }
fn async_accept(listener: TcpListener, timeout_ms: Int) -> Result[TcpStream, NetError] effects { net, concurrency }
fn async_tcp_send(stream: TcpStream, payload: Bytes, timeout_ms: Int) -> Result[Int, NetError] effects { net, concurrency }
fn async_tcp_recv(stream: TcpStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, concurrency }
fn async_tcp_recv_u32(stream: TcpStream, max_bytes: ByteCountU32, timeout_ms: Int) -> Result[Bytes, NetError] effects { net, concurrency }
fn udp_bind(addr: String) -> Result[UdpSocket, NetError] effects { net } capabilities { net }
fn udp_local_addr(socket: UdpSocket) -> Result[String, NetError] effects { net }
fn udp_send_to(socket: UdpSocket, addr: String, payload: Bytes) -> Result[Int, NetError] effects { net } capabilities { net }
fn udp_recv_from(socket: UdpSocket, max_bytes: Int, timeout_ms: Int) -> Result[UdpPacket, NetError] effects { net }
fn udp_recv_from_u32(socket: UdpSocket, max_bytes: ByteCountU32, timeout_ms: Int) -> Result[UdpPacket, NetError] effects { net }
fn udp_close(socket: UdpSocket) -> Result[Bool, NetError] effects { net }
fn dns_lookup(host: String) -> Result[String, NetError] effects { net } capabilities { net }
fn dns_lookup_all(host: String) -> Result[Vec[String], NetError] effects { net } capabilities { net }
fn dns_reverse(addr: String) -> Result[String, NetError] effects { net } capabilities { net }

type NetPortU16 = UInt16
fn net_int_to_u16(value: Int) -> Result[NetPortU16, NetError]
fn net_u16_to_int(value: NetPortU16) -> Int
fn net_format_host_port(host: String, port: NetPortU16) -> String
fn net_parse_host_port(endpoint: String) -> Result[(String, NetPortU16), NetError]
fn tcp_connect_host_port(host: String, port: NetPortU16, timeout_ms: Int) -> Result[TcpStream, NetError] effects { net } capabilities { net }
fn tcp_listen_host_port(host: String, port: NetPortU16) -> Result[TcpListener, NetError] effects { net } capabilities { net }
fn udp_bind_host_port(host: String, port: NetPortU16) -> Result[UdpSocket, NetError] effects { net } capabilities { net }
fn tcp_local_endpoint[S: TcpSocket](socket: S) -> Result[(String, NetPortU16), NetError] effects { net }
```

Notes:

- `TcpListener`, `TcpStream` and `UdpSocket` have one owner, which closes them. See [Ownership of resource handles](reference/memory.md#ownership-of-resource-handles).
- The field `handle` of these types belongs to `std` (`E2102`), and there is no function that makes a socket out of a number. A program cannot use a socket that it inherits from the process that started it.
- The tables of files, processes, sockets and TLS streams grow as needed.
- Runtime handle limits are configurable at process start (invalid/out-of-range values fall back to defaults):
  - `AIC_RT_LIMIT_FS_FILES`, `AIC_RT_LIMIT_PROC_HANDLES`, `AIC_RT_LIMIT_NET_HANDLES`, `AIC_RT_LIMIT_TLS_HANDLES` (default: no fixed limit)
  - `AIC_RT_LIMIT_ROUTER_ROUTES`: routes of one router (default: no fixed limit)
  - `AIC_RT_LIMIT_NET_ASYNC_OPS` (default/max: `512`)
  - `AIC_RT_LIMIT_NET_ASYNC_QUEUE` (default/max: `64`)
  - `AIC_RT_LIMIT_NET_ASYNC_WORKERS` (default: `1`, max: `32`, clamped to the async op limit)
  - `AIC_RT_LIMIT_TLS_ASYNC_OPS` (default/max: `256`)
  - `AIC_RT_LIMIT_FS_ASYNC_OPS` (default: `128`)
  - `AIC_RT_LIMIT_CONC_TASKS` / `AIC_RT_LIMIT_CONC_CHANNELS` / `AIC_RT_LIMIT_CONC_MUTEXES` / `AIC_RT_LIMIT_CONC_ARCS` (default: no fixed limit)
  - Tasks, channels and locks end with their last copy, so these limits count the objects open at the same time (see `docs/io-concurrency-runtime.md#tasks-atomics-and-thread-locals-end-by-themselves`).
- The limit of `tcp_connect` holds for all addresses of a name together, but not for the look-up of the name. When an address gives no answer in 250 ms, the next one gets its try at the same time, if possible of the other family (IPv4, IPv6). The first connection wins.
- `tcp_recv` and async recv wait paths return `NetError::ConnectionClosed` on peer EOF/close.
- A socket that the program closed gives `NetError::ConnectionClosed` too, in every function of `std.net`. `NetError::InvalidInput` is only for a wrong argument, for example a negative number of bytes.
- `async_cancel_*` keeps peer-close distinct by surfacing `NetError::Cancelled` on cancelled waits.
- `dns_lookup_all` returns de-duplicated numeric addresses sorted lexicographically for deterministic failover iteration.
- Windows `std.net` service-library contract:
  - Supported and CI-smoke-backed: TCP loopback (`tcp_listen`, `tcp_local_addr`, `tcp_connect`, `tcp_accept`, `tcp_send`, `tcp_recv`, `tcp_close`) and async transport lifecycle (`async_accept_submit`, `async_tcp_recv_submit`, `async_wait_*`, `async_cancel_*`, `async_shutdown`) on the shared Windows backend.
  - Partial on Windows: UDP/DNS/socket tuning/shutdown/peer-address helpers are implemented in the shared runtime backend, but are not yet covered by Windows CI smoke; service libraries targeting Windows should keep typed fallbacks around those paths until broader validation lands.
  - Unsupported socket-option/platform paths return `NetError::Io` deterministically; invalid-handle/type misuse remains `NetError::InvalidInput`.
- `tcp_send_timeout` and `tcp_stream_send_timeout` have one time limit for the whole text. After a `Timeout`, a part of the text can be sent already. `tcp_send` has no limit and waits until all is sent.
- A receive with a limit of 0 bytes returns no bytes at once, and says nothing about the connection.
- `net_format_host_port` writes an IPv6 address with brackets, `[::1]:80`. `net_parse_host_port` and the `*_endpoint` functions return its host without them.
- `tcp_stream_recv_exact*` keeps reading until `expected_bytes` is satisfied or the deadline expires.
- `tcp_stream_recv_framed*` expects a 4-byte big-endian length prefix and enforces `max_frame_bytes`.
- Both take everything or nothing. A call that fails leaves the bytes that came in the stream, also the length of a frame, so the same call can come again after a `Timeout`, and `tcp_recv` can read the part. A frame above `max_frame_bytes` stays in the stream too. Example: `examples/io/exact_reads.aic`.
- `tcp_set_nodelay` and `tcp_set_keepalive` toggle runtime socket flags and can be read back with `tcp_get_*`.
- `tcp_set/get_keepalive_idle_secs`, `tcp_set/get_keepalive_interval_secs`, and `tcp_set/get_keepalive_count` tune keepalive probe behavior where supported.
- Fixed-width wrappers (`*_u32`) are available for keepalive tunables and preserve deterministic `Int <-> UInt32` boundary checks.
- `tcp_peer_addr` / `tcp_stream_peer_addr` expose remote endpoint identity for telemetry and policy checks.
- `tcp_shutdown*` / `tcp_stream_shutdown*` expose half-close/full-close controls for protocol flow control.
- `tcp_set_send_buffer_size` and `tcp_set_recv_buffer_size` request kernel buffer sizes; read-back values may differ by platform/kernel.
- `tcp_get_send_buffer_size_u32` / `tcp_get_recv_buffer_size_u32` expose validated non-negative getter surfaces without changing runtime `Int` intrinsics.
- Async lifecycle control surface is protocol-neutral:
  - An operation counts its copies, and the last copy ends it: [Async Operations End by Themselves](io-concurrency-runtime.md#async-operations-end-by-themselves).
  - `async_cancel_*` returns `Ok(true)` when cancellation is applied and `Ok(false)` when the op already completed.
  - `async_poll_*` maps pending state to `Ok(None())` via zero-timeout waits.
  - `async_wait_many_*` returns the winning operation index and payload/value across arbitrary in-flight op sets.
  - `async_wait_any_*` is a compatibility wrapper over `async_wait_many_*` for two-op selection.
  - `async_runtime_pressure` exposes active/queued snapshot metrics and configured limits for adaptive submit gating.
  - Net async pressure is aggregated across the worker pool; `queue_depth` / `queue_limit` describe the shared submission queue, not a per-worker queue.
  - Phase-1 fixed-width wrappers expose non-negative domains via `UInt32` (`*_u32` APIs) without breaking legacy `Int` signatures.
- Recommended baseline for protocol clients: enable `tcp_set_nodelay(..., true)` for request/response latency and `tcp_set_keepalive(..., true)` for pooled long-lived connections, then tune buffer sizes with measured traffic.
- Tune keepalive probes with `tcp_set_keepalive_idle_secs`, `tcp_set_keepalive_interval_secs`, and `tcp_set_keepalive_count` when idle-failure detection latency matters.
- Capacity planning baseline: set `AIC_RT_LIMIT_NET_ASYNC_OPS` to peak in-flight async ops per process, size `AIC_RT_LIMIT_NET_ASYNC_QUEUE` to absorb expected burst submissions, and raise `AIC_RT_LIMIT_NET_ASYNC_WORKERS` above `1` when service libraries need to spread async socket progress across multiple cores.
- Failover baseline: call `dns_lookup_all(host)` once per retry window, then iterate returned addresses in order while applying your per-attempt timeout budget.
- For unsupported socket options/platforms, socket-tuning APIs return `NetError::Io` deterministically.
- Socket-control calls on a socket that the program closed return `NetError::ConnectionClosed`. A shutdown of a stream that the peer closed can return it too: that depends on the platform.
- Port-domain policy for Wave 5A uses bounded unsigned ports (`UInt16`) for typed parse/format wrappers while keeping existing `addr: String` compatibility signatures unchanged.
- Wave 5C typed endpoint ABI contract:
  - Runtime boundary is unchanged: lower-level net runtime and intrinsics continue to consume/produce `addr: String` endpoints.
  - Typed wrappers are additive and deterministic (`NetPortU16`, `*_host_port`, `tcp_local_endpoint`, `net_format_host_port`, `net_parse_host_port`).
  - `net_int_to_u16` accepts only `0..=65535`; out-of-range values deterministically return `NetError::InvalidInput`.
  - `net_parse_host_port` parses exactly one `host:port` boundary and rejects missing/extra separators with `NetError::InvalidInput`.
  - `net_format_host_port` is canonical formatter behavior: decimal port, no hidden runtime-side widening/narrowing, no ABI field-layout changes.
- Runnable lifecycle example: `examples/io/async_lifecycle_controls.aic`.
- Runnable worker-pool example: `examples/io/async_net_worker_pool.aic`.
- Runnable wait-many orchestration example: `examples/io/async_wait_many_orchestration.aic`.
- Adaptive pressure-gating example: `examples/io/async_runtime_pressure_gating.aic`.
- Typed endpoint migration example: `examples/data/net_typed_endpoint_u16.aic`.
- Scalar taxonomy artifact for prior wave baseline: `docs/io-fixed-width-taxonomy-wave2.md`.
- Wave 5A adoption matrix artifacts: `docs/numeric-api-adoption-wave5.md` and `docs/numeric-api-adoption-wave5.json`.

## `std.tls`

```aic fragment
enum TlsError {
    HandshakeFailed,
    CertificateInvalid,
    CertificateExpired,
    HostnameMismatch,
    ProtocolError,
    ConnectionClosed,
    Cancelled,
    Io,
    Timeout,
    ServerNameMissing,
}

struct TlsConfig {
    verify_server: Bool,
    ca_cert_pem: Option[String],
    client_cert_pem: Option[String],
    client_key_pem: Option[String],
    server_name: Option[String],
}

struct TlsStream {
    pub(crate) handle: Int,
}

struct TlsAsyncIntSelection {
    index: Int,
    value: Int,
}

struct TlsAsyncStringSelection {
    index: Int,
    payload: Bytes,
}

struct TlsAsyncIntSelectionU32 {
    index: UInt32,
    value: TlsByteCountU32,
}

struct TlsAsyncStringSelectionU32 {
    index: UInt32,
    payload: Bytes,
}

enum TlsVersion {
    Tls12,
    Tls13,
}

type TlsVersionCode = UInt8;

fn default_tls_config() -> TlsConfig
fn unsafe_insecure_tls_config(server_name: Option[String]) -> TlsConfig
fn tls_connect_with_config(stream: TcpStream, config: TlsConfig) -> Result[TlsStream, TlsError] effects { net }
fn tls_connect(stream: TcpStream, hostname: String, config: TlsConfig) -> Result[TlsStream, TlsError] effects { net }
fn tls_upgrade(stream: TcpStream, hostname: String, config: TlsConfig) -> Result[TlsStream, TlsError] effects { net }
fn tls_connect_addr(addr: String, config: TlsConfig, timeout_ms: Int) -> Result[TlsStream, TlsError] effects { net } capabilities { net }
fn tls_connect_timeout(stream: TcpStream, config: TlsConfig, timeout_ms: Int) -> Result[TlsStream, TlsError] effects { net }
fn tls_accept_stream(stream: TcpStream, config: TlsConfig, timeout_ms: Int) -> Result[TlsStream, TlsError] effects { net }
fn tls_accept_timeout(listener: TcpListener, config: TlsConfig, timeout_ms: Int) -> Result[TlsStream, TlsError] effects { net }
fn tls_accept(listener: TcpListener, config: TlsConfig) -> Result[TlsStream, TlsError] effects { net }
fn tls_send(stream: TlsStream, payload: String) -> Result[Int, TlsError] effects { net }
fn tls_send_bytes(stream: TlsStream, data: Bytes) -> Result[Int, TlsError] effects { net }
fn tls_send_timeout(stream: TlsStream, payload: String, timeout_ms: Int) -> Result[Int, TlsError] effects { net }
fn tls_send_bytes_timeout(stream: TlsStream, data: Bytes, timeout_ms: Int) -> Result[Int, TlsError] effects { net }
fn tls_recv(stream: TlsStream, max_bytes: Int, timeout_ms: Int) -> Result[String, TlsError] effects { net }
fn tls_recv_u32(stream: TlsStream, max_bytes: TlsByteCountU32, timeout_ms: Int) -> Result[String, TlsError] effects { net }
fn tls_recv_bytes(stream: TlsStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, TlsError] effects { net }
fn tls_recv_bytes_u32(stream: TlsStream, max_bytes: TlsByteCountU32, timeout_ms: Int) -> Result[Bytes, TlsError] effects { net }
fn tls_async_send_submit(stream: TlsStream, data: Bytes, timeout_ms: Int) -> Result[AsyncIntOp, TlsError] effects { net, concurrency }
fn tls_async_recv_submit(stream: TlsStream, max_bytes: Int, timeout_ms: Int) -> Result[AsyncStringOp, TlsError] effects { net, concurrency }
fn tls_async_recv_submit_u32(stream: TlsStream, max_bytes: TlsByteCountU32, timeout_ms: Int) -> Result[AsyncStringOp, TlsError] effects { net, concurrency }
fn tls_async_wait_int(op: AsyncIntOp, timeout_ms: Int) -> Result[Int, TlsError] effects { net, concurrency }
fn tls_async_wait_string(op: AsyncStringOp, timeout_ms: Int) -> Result[Bytes, TlsError] effects { net, concurrency }
fn tls_async_cancel_int(op: AsyncIntOp) -> Result[Bool, TlsError] effects { net, concurrency }
fn tls_async_cancel_string(op: AsyncStringOp) -> Result[Bool, TlsError] effects { net, concurrency }
fn tls_async_poll_int(op: AsyncIntOp) -> Result[Option[Int], TlsError] effects { net, concurrency }
fn tls_async_poll_string(op: AsyncStringOp) -> Result[Option[Bytes], TlsError] effects { net, concurrency }
fn tls_async_wait_many_int(ops: Vec[AsyncIntOp], timeout_ms: Int) -> Result[TlsAsyncIntSelection, TlsError] effects { net, concurrency, time }
fn tls_async_wait_many_int_u32(ops: Vec[AsyncIntOp], timeout_ms: Int) -> Result[TlsAsyncIntSelectionU32, TlsError] effects { net, concurrency, time }
fn tls_async_wait_many_string(ops: Vec[AsyncStringOp], timeout_ms: Int) -> Result[TlsAsyncStringSelection, TlsError] effects { net, concurrency, time }
fn tls_async_wait_many_string_u32(ops: Vec[AsyncStringOp], timeout_ms: Int) -> Result[TlsAsyncStringSelectionU32, TlsError] effects { net, concurrency, time }
fn tls_async_wait_any_int(op1: AsyncIntOp, op2: AsyncIntOp, timeout_ms: Int) -> Result[TlsAsyncIntSelection, TlsError] effects { net, concurrency, time }
fn tls_async_wait_any_int_u32(op1: AsyncIntOp, op2: AsyncIntOp, timeout_ms: Int) -> Result[TlsAsyncIntSelectionU32, TlsError] effects { net, concurrency, time }
fn tls_async_wait_any_string(op1: AsyncStringOp, op2: AsyncStringOp, timeout_ms: Int) -> Result[TlsAsyncStringSelection, TlsError] effects { net, concurrency, time }
fn tls_async_wait_any_string_u32(op1: AsyncStringOp, op2: AsyncStringOp, timeout_ms: Int) -> Result[TlsAsyncStringSelectionU32, TlsError] effects { net, concurrency, time }
fn tls_async_runtime_pressure() -> Result[AsyncRuntimePressure, TlsError] effects { net, concurrency } capabilities { concurrency, net }
fn tls_async_runtime_pressure_u32() -> Result[AsyncRuntimePressureU32, TlsError] effects { net, concurrency } capabilities { concurrency, net }
fn tls_async_send(stream: TlsStream, data: Bytes, timeout_ms: Int) -> Result[Int, TlsError] effects { net, concurrency }
fn tls_async_recv(stream: TlsStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, TlsError] effects { net, concurrency }
fn tls_async_recv_u32(stream: TlsStream, max_bytes: TlsByteCountU32, timeout_ms: Int) -> Result[Bytes, TlsError] effects { net, concurrency }
fn tls_async_shutdown() -> Result[Bool, TlsError] effects { net, concurrency } capabilities { concurrency, net }
fn tls_frame_len_be_u32(header: Bytes) -> Result[TlsFrameLengthU32, TlsError]
fn tls_recv_exact_deadline(stream: TlsStream, expected_bytes: Int, deadline_ms: Int) -> Result[Bytes, TlsError] effects { net, time }
fn tls_recv_exact_deadline_u32(stream: TlsStream, expected_bytes: TlsByteCountU32, deadline_ms: Int) -> Result[Bytes, TlsError] effects { net, time }
fn tls_recv_exact(stream: TlsStream, expected_bytes: Int, timeout_ms: Int) -> Result[Bytes, TlsError] effects { net, time }
fn tls_recv_exact_u32(stream: TlsStream, expected_bytes: TlsByteCountU32, timeout_ms: Int) -> Result[Bytes, TlsError] effects { net, time }
fn tls_recv_framed_deadline(stream: TlsStream, max_frame_bytes: Int, deadline_ms: Int) -> Result[Bytes, TlsError] effects { net, time }
fn tls_recv_framed_deadline_u32(stream: TlsStream, max_frame_bytes: TlsFrameLengthU32, deadline_ms: Int) -> Result[Bytes, TlsError] effects { net, time }
fn tls_recv_framed(stream: TlsStream, max_frame_bytes: Int, timeout_ms: Int) -> Result[Bytes, TlsError] effects { net, time }
fn tls_recv_framed_u32(stream: TlsStream, max_frame_bytes: TlsFrameLengthU32, timeout_ms: Int) -> Result[Bytes, TlsError] effects { net, time }
fn tls_close(stream: TlsStream) -> Result[Bool, TlsError] effects { net }
fn byte_stream_recv(stream: ByteStream, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, ByteStreamError] effects { net }
fn byte_stream_recv_u32(stream: ByteStream, max_bytes: TlsByteCountU32, timeout_ms: Int) -> Result[Bytes, ByteStreamError] effects { net }
fn byte_stream_recv_exact_deadline(stream: ByteStream, expected_bytes: Int, deadline_ms: Int) -> Result[Bytes, ByteStreamError] effects { net, time }
fn byte_stream_recv_exact_deadline_u32(stream: ByteStream, expected_bytes: TlsByteCountU32, deadline_ms: Int) -> Result[Bytes, ByteStreamError] effects { net, time }
fn byte_stream_recv_exact(stream: ByteStream, expected_bytes: Int, timeout_ms: Int) -> Result[Bytes, ByteStreamError] effects { net, time }
fn byte_stream_recv_exact_u32(stream: ByteStream, expected_bytes: TlsByteCountU32, timeout_ms: Int) -> Result[Bytes, ByteStreamError] effects { net, time }
fn byte_stream_recv_framed_deadline(stream: ByteStream, max_frame_bytes: Int, deadline_ms: Int) -> Result[Bytes, ByteStreamError] effects { net, time }
fn byte_stream_recv_framed_deadline_u32(stream: ByteStream, max_frame_bytes: TlsFrameLengthU32, deadline_ms: Int) -> Result[Bytes, ByteStreamError] effects { net, time }
fn byte_stream_recv_framed(stream: ByteStream, max_frame_bytes: Int, timeout_ms: Int) -> Result[Bytes, ByteStreamError] effects { net, time }
fn byte_stream_recv_framed_u32(stream: ByteStream, max_frame_bytes: TlsFrameLengthU32, timeout_ms: Int) -> Result[Bytes, ByteStreamError] effects { net, time }
fn byte_stream_send_timeout(stream: ByteStream, payload: Bytes, timeout_ms: Int) -> Result[Int, ByteStreamError] effects { net }
fn tls_peer_subject(stream: TlsStream) -> Result[String, TlsError] effects { net }
fn tls_peer_issuer(stream: TlsStream) -> Result[String, TlsError] effects { net }
fn tls_peer_fingerprint_sha256(stream: TlsStream) -> Result[String, TlsError] effects { net }
fn tls_peer_san_entries(stream: TlsStream) -> Result[Vec[String], TlsError] effects { net }
fn tls_peer_cn(stream: TlsStream) -> Result[String, TlsError] effects { net }
fn tls_version_to_code(version: TlsVersion) -> TlsVersionCode
fn tls_version_from_code(code: TlsVersionCode) -> Result[TlsVersion, TlsError]
fn tls_version_code(stream: TlsStream) -> Result[TlsVersionCode, TlsError] effects { net }
fn tls_version(stream: TlsStream) -> Result[TlsVersion, TlsError] effects { net }
```

Notes:

- `default_tls_config()` is secure-by-default (`verify_server: true`).
- `unsafe_insecure_tls_config(...)` is the explicit unsafe override path (`verify_server: false`).
- Unsafe override emits runtime audit warning tag: `AIC_TLS_POLICY_UNSAFE`.
- Machine-readable policy contract: `docs/security-ops/tls-policy.v1.json`.
- The three `_pem` fields of `TlsConfig` hold the text of a PEM file, not its path. The program reads the file with `std.fs`, so only the function that reads it needs the effect and the capability `fs`. Text without a certificate is `CertificateInvalid` in `ca_cert_pem` and `ProtocolError` in the other two.
- More certificates after the first one in `client_cert_pem` go to the other side too, so it can check the whole chain. A server uses the same two fields for its own certificate and key.
- With `verify_server: true`, the certificate has to name the server. `tls_connect_addr` takes the name from `config.server_name` or, without one, from its address; `tls_connect_with_config` and `tls_connect_timeout` return `TlsError::ServerNameMissing` when `config.server_name` is `None()`. For an IP address, the certificate has to name the address: [The Name of the Server](std-api/tls.md#the-name-of-the-server).
- `tls_connect_with_config` makes the handshake on an open TCP connection, with the name in `config.server_name`.
- `tls_connect` / `tls_upgrade` are explicit hostname-aware wrappers for StartTLS-style upgrades over existing TCP handles.
- With `verify_server: true`, the host name is matched against `subjectAltName` DNS entries only, never the subject CN, on OpenSSL 3.x and 4.x alike; a CN-only certificate fails with `TlsError::HostnameMismatch`. Supported OpenSSL versions: see `docs/std-api/tls.md`.
- `tls_connect_addr` performs TCP connect + TLS handshake in one call, and `timeout_ms` is the limit for both together.
- `tls_accept` / `tls_accept_timeout` provide server-side TLS wrapping over listener handles. The limit counts for the wait for a client, and then again for the handshake. The other clients wait in that time.
- `tls_accept_stream` makes the handshake as a server on a connection of `tcp_accept`. A server for more than one client calls it in a task of the connection, so a client that sends nothing holds only its own task: [server example](std-api/tls.md#server-example-many-clients).
- `tls_connect_timeout` makes the handshake as a client on an open connection, with a limit. `tls_connect`, `tls_upgrade` and `tls_connect_with_config` have none.
- A handshake that the other side ends gives `TlsError::ConnectionClosed`.
- A stream or listener that the program closed gives `TlsError::ConnectionClosed`. `TlsError::ProtocolError` is only for a wrong argument or configuration.
- `tls_recv_exact*` and `tls_recv_framed*` take everything or nothing, as in `std.net`, and return `TlsError::Timeout` when the time is over. The functions of `ByteStream` do the same for both kinds of streams.
- `tls_send_bytes` / `tls_recv_bytes` are the stable binary payload APIs for protocol clients.
- `tls_send_timeout` / `tls_send_bytes_timeout` provide timeout-bounded TLS write APIs.
- TLS async submit/wait APIs are bytes-first and typed:
  - `tls_async_send_submit` / `tls_async_recv_submit`
  - `tls_async_wait_int` / `tls_async_wait_string`
  - `tls_async_cancel_*` / `tls_async_poll_*` / `tls_async_wait_many_*`
  - `tls_async_wait_any_*` compatibility wrappers over `tls_async_wait_many_*` for two-op selection
  - `tls_async_runtime_pressure` for slot-backed runtime capacity snapshots (`queue_depth` mirrors occupied TLS async slots and `queue_limit` mirrors the configured TLS async slot limit)
  - convenience wrappers `tls_async_send` / `tls_async_recv`
  - phase-1 fixed-width wrappers (`*_u32`) for byte-count, frame-length, selection-index, and pressure-counter domains.
- `byte_stream_send_timeout` applies timeout-bounded writes across TCP and TLS streams.
- `tls_recv` / `tls_recv_bytes` return `TlsError::ConnectionClosed` on peer EOF/close while timeout remains non-close (`TlsError::Timeout`).
- `tls_send_timeout` deadline expiry maps to `TlsError::Timeout`.
- `tls_async_wait_*` timeout returns `TlsError::Timeout` and keeps the op pending so a later wait can retry.
- `tls_async_cancel_*` marks pending ops as cancelled and surfaces `TlsError::Cancelled` from subsequent waits.
- Re-waiting a consumed TLS async op returns `TlsError::ProtocolError`.
- The last copy of a TLS async op ends it, as for `std.net`. Data that a receive got already goes back into the stream.
- Runnable async TLS submit/wait example: `examples/io/tls_async_submit_wait.aic`.
- TLS peer metadata APIs (`tls_peer_subject`, `tls_peer_issuer`, `tls_peer_fingerprint_sha256`, `tls_peer_san_entries`) expose generic inputs for external pinning/compliance policies.
- `tls_peer_san_entries` returns an empty vector when SAN is absent while unsupported metadata paths map to `TlsError::ProtocolError`.
- Generic TLS metadata pinning scaffold example: `examples/io/tls_metadata_pinning_scaffold.aic`.
- `tls_recv_exact*` and `byte_stream_recv_exact*` are deadline-based exact byte readers.
- `tls_recv_framed*` and `byte_stream_recv_framed*` decode a 4-byte big-endian length prefix and enforce frame-size bounds.
- `tls_version_code` reports bounded negotiated protocol codes (`12` or `13`) and `tls_version` remains the compatibility enum wrapper (`Tls12` or `Tls13`).
- `tls_peer_cn` gives the last common name (CN) in the subject of the certificate. It is `ProtocolError` when there is none. It does not check the other side: `tls_connect` compares the name of the host with the certificate.
- Canonical deterministic Postgres-style secure client replay: `examples/io/postgres_tls_scram_reference.aic`.
- Replay contract: `docs/security-ops/postgres-tls-scram-replay.v1.json`.
- A program that opens TLS connections needs OpenSSL when `aic` compiles it, and without it `aic build` stops with `E5040`. See [OpenSSL versions](std-api/tls.md#openssl).
- Scalar taxonomy artifact for prior wave baseline: `docs/io-fixed-width-taxonomy-wave2.md`.
- Wave 5A adoption matrix artifacts: `docs/numeric-api-adoption-wave5.md` and `docs/numeric-api-adoption-wave5.json`.

## `std.secure_errors`

```aic fragment
struct SecureErrorInfo {
    module_name: String,
    code: String,
    category: String,
    retryable: Bool,
}

enum PoolErrorContract {
    MaxSizeReached,
    Timeout,
    ConnectionFailed,
    Closed,
    HealthCheckFailed,
}

fn buffer_error_info(err: BufferError) -> SecureErrorInfo
fn crypto_error_info(err: CryptoError) -> SecureErrorInfo
fn tls_error_info(err: TlsError) -> SecureErrorInfo
fn pool_error_info(err: PoolErrorContract) -> SecureErrorInfo
```

Notes:

- Canonical machine-readable contract: `docs/errors/secure-networking-error-contract.v1.json`.
- Existing error `code` values, `category`, and `retryable` flags are compatibility-stable.
- Contract is additive-only for future changes.

## `std.time`

```aic fragment
enum TimeError {
    InvalidFormat,
    InvalidDate,
    InvalidTime,
    InvalidOffset,
    InvalidInput,
    Internal,
}

struct DateTime {
    year: Int,
    month: Int,
    day: Int,
    hour: Int,
    minute: Int,
    second: Int,
    millisecond: Int,
    offset_minutes: Int,
}

fn now_ms() -> Int effects { time } capabilities { time }
fn now() -> Int effects { time } capabilities { time }
fn monotonic_ms() -> Int effects { time } capabilities { time }
fn sleep_ms(ms: Int) -> () effects { time } capabilities { time }
fn parse_rfc3339(text: String) -> Result[DateTime, TimeError] effects { time }
fn parse_iso8601(text: String) -> Result[DateTime, TimeError] effects { time }
fn format_rfc3339(value: DateTime) -> Result[String, TimeError] effects { time }
fn format_iso8601(value: DateTime) -> Result[String, TimeError] effects { time }
fn deadline_after_ms(timeout_ms: Int) -> Int effects { time } capabilities { time }
fn remaining_ms(deadline_ms: Int) -> Int effects { time } capabilities { time }
fn timeout_expired(deadline_ms: Int) -> Bool effects { time } capabilities { time }
fn sleep_until(deadline_ms: Int) -> () effects { time } capabilities { time }
```

Notes:

- `now()` is compatibility API and is deprecated in policy metadata in favor of `now_ms()`.
- `parse_rfc3339` requires timezone and seconds.
- `parse_iso8601` accepts date-only and timezone-optional forms.

## `std.rand`

```aic fragment
fn seed(seed_value: Int) -> () effects { rand } capabilities { rand }
fn random_int() -> Int effects { rand } capabilities { rand }
fn random_bool() -> Bool effects { rand } capabilities { rand }
fn random_range(min_inclusive: Int, max_exclusive: Int) -> Int effects { rand } capabilities { rand }

fn secure_bytes(count: Int) -> Result[Bytes, RandError] effects { rand } capabilities { rand }
fn secure_int() -> Result[Int, RandError] effects { rand } capabilities { rand }
fn secure_range(min_inclusive: Int, max_exclusive: Int) -> Result[Int, RandError] effects { rand } capabilities { rand }
```

Notes:

- `seed(...)` makes sequences deterministic.
- `random_range(a, b)` returns `a` when `b <= a`.
- `random_*` are pseudo-random and must not be used for secrets. `secure_*`
  read the operating system's cryptographically secure generator, cannot be
  seeded, and return `RandError` (`InvalidInput`, `Unavailable`, `Internal`)
  instead of falling back. See `docs/io-runtime/net-time-rand.md`.

## `std.retry`

```aic fragment
struct RetryConfig {
    max_attempts: Int,
    initial_backoff_ms: Int,
    backoff_multiplier: Int,
    max_backoff_ms: Int,
    jitter_enabled: Bool,
    jitter_ms: Int,
}

struct RetryResult[T] {
    result: Result[T, String],
    attempts: Int,
    elapsed_ms: Int,
}

fn default_retry_config() -> RetryConfig
fn retry[T, effect E](config: RetryConfig, operation: Fn() -> Result[T, String] effects { E }) -> RetryResult[T] effects { time, rand, E } capabilities { rand, time }
fn with_timeout[T, effect E](timeout_ms: Int, operation: Fn() -> T effects { E }) -> Result[T, String] effects { time, E }
```

Notes:

- `retry` uses exponential backoff (`initial_backoff_ms`, `backoff_multiplier`) capped by `max_backoff_ms`.
- Jitter is optional and controlled by `jitter_enabled` + `jitter_ms`.
- `RetryResult` always reports `attempts` and total `elapsed_ms`.
- `with_timeout` enforces deadline checks before and after operation execution; the wrapped operation is not force-cancelled mid-call.
- Secure pooled retry reference (including timeout/capacity negatives): `examples/io/postgres_tls_scram_reference.aic`.

## `std.pool`

```aic fragment
enum PoolError {
    MaxSizeReached,
    Timeout,
    ConnectionFailed,
    Closed,
    HealthCheckFailed,
}

struct PoolConfig {
    min_size: Int,
    max_size: Int,
    acquire_timeout_ms: Int,
    idle_timeout_ms: Int,
    max_lifetime_ms: Int,
    health_check_ms: Int,
}

struct Pool[T] {
    handle: Int,
}

struct PooledConn[T] {
    handle: Int,
    value: T,
}

struct PoolStats {
    total: Int,
    idle: Int,
    in_use: Int,
    created: Int,
    destroyed: Int,
}

fn new_pool[T, effect E](
    config: PoolConfig,
    create: Fn() -> Result[T, PoolError] effects { E },
    health_check: Fn(T) -> Bool effects { E },
    destroy: Fn(T) -> () effects { E },
) -> Result[Pool[T], PoolError] effects { concurrency, E } capabilities { concurrency }

fn acquire[T](pool: Pool[T]) -> Result[PooledConn[T], PoolError] effects { concurrency }
fn release[T](conn: PooledConn[T]) -> () effects { concurrency }
fn discard[T](conn: PooledConn[T]) -> () effects { concurrency }
fn pool_stats[T](pool: Pool[T]) -> PoolStats effects { concurrency }
fn close_pool[T](pool: Pool[T]) -> () effects { concurrency }
```

Notes:

- The pool calls the three functions in a thread of its own, so their effects count for the caller of `new_pool` and not for `acquire`.
- Use typed callback bindings (`Fn() -> Result[Conn, PoolError] effects { net }`, etc.) and a typed `pool_result: Result[Pool[Conn], PoolError]` binding for stable inference.
- `discard(...)` is for broken resources; it destroys and rotates capacity.
- `pool_stats(...)` is safe for runtime observability and CI assertions. It returns all-zero stats when the manager does not answer within 20 ms; retry when that matters.
- Every `acquire(...)` round and `pool_stats(...)` call opens a reply channel and closes it before returning, which frees its runtime slot, so a process can make any number of these calls. See `docs/io-runtime/connection-pool.md#channel-usage`.
- A timed-out `acquire(...)` never leaks a lease: a connection granted after the caller gave up returns to the idle list.
- Idle, lifetime and health-check intervals count manager loop iterations (at least 1 ms each), so expiry can happen later than the configured time under load, never earlier.
- Runnable reference: `examples/io/connection_pool.aic`.

## `std.buffer`

```aic fragment
enum BufferError {
    Underflow,
    Overflow,
    InvalidUtf8,
    InvalidInput,
}

struct ByteBuffer {
    pub(crate) handle: Int,
}

type BufferCapacityU32 = UInt32
type BufferOffsetU32 = UInt32
type BufferCountU32 = UInt32

fn new_buffer(capacity: Int) -> ByteBuffer
fn new_buffer_u32(capacity: BufferCapacityU32) -> Result[ByteBuffer, BufferError]
fn new_growable_buffer(initial_capacity: Int, max_capacity: Int) -> Result[ByteBuffer, BufferError]
fn new_growable_buffer_u32(initial_capacity: BufferCapacityU32, max_capacity: BufferCapacityU32) -> Result[ByteBuffer, BufferError]
fn buffer_from_bytes(data: Bytes) -> ByteBuffer
fn buffer_to_bytes(buf: ByteBuffer) -> Bytes

fn buf_position(buf: ByteBuffer) -> Int
fn buf_remaining(buf: ByteBuffer) -> Int
fn buf_position_u32(buf: ByteBuffer) -> Result[BufferOffsetU32, BufferError]
fn buf_remaining_u32(buf: ByteBuffer) -> Result[BufferCountU32, BufferError]
fn buf_size(buf: ByteBuffer) -> Int
fn buf_size_u32(buf: ByteBuffer) -> Result[BufferCountU32, BufferError]
fn buf_seek(buf: ByteBuffer, position: Int) -> Result[(), BufferError]
fn buf_seek_u32(buf: ByteBuffer, position: BufferOffsetU32) -> Result[(), BufferError]
fn buf_reset(buf: ByteBuffer) -> ()
fn buf_close(buf: ByteBuffer) -> Result[Bool, BufferError]
fn buf_peek_u8(buf: ByteBuffer, position: Int) -> Result[UInt8, BufferError]
fn buf_slice(buf: ByteBuffer, start: Int, length: Int) -> Result[ByteBuffer, BufferError]
fn buf_slice_u32(buf: ByteBuffer, start: BufferOffsetU32, length: BufferCountU32) -> Result[ByteBuffer, BufferError]

fn buf_read_u8(buf: ByteBuffer) -> Result[UInt8, BufferError]
fn buf_read_i16_be(buf: ByteBuffer) -> Result[Int16, BufferError]
fn buf_read_u16_be(buf: ByteBuffer) -> Result[UInt16, BufferError]
fn buf_read_i32_be(buf: ByteBuffer) -> Result[Int32, BufferError]
fn buf_read_u32_be(buf: ByteBuffer) -> Result[UInt32, BufferError]
fn buf_read_i64_be(buf: ByteBuffer) -> Result[Int64, BufferError]
fn buf_read_u64_be(buf: ByteBuffer) -> Result[UInt64, BufferError]
fn buf_read_i16_le(buf: ByteBuffer) -> Result[Int16, BufferError]
fn buf_read_u16_le(buf: ByteBuffer) -> Result[UInt16, BufferError]
fn buf_read_i32_le(buf: ByteBuffer) -> Result[Int32, BufferError]
fn buf_read_u32_le(buf: ByteBuffer) -> Result[UInt32, BufferError]
fn buf_read_i64_le(buf: ByteBuffer) -> Result[Int64, BufferError]
fn buf_read_u64_le(buf: ByteBuffer) -> Result[UInt64, BufferError]
fn buf_read_bytes(buf: ByteBuffer, count: Int) -> Result[Bytes, BufferError]
fn buf_read_bytes_u32(buf: ByteBuffer, count: BufferCountU32) -> Result[Bytes, BufferError]
fn buf_read_cstring(buf: ByteBuffer) -> Result[String, BufferError]
fn buf_read_length_prefixed(buf: ByteBuffer) -> Result[Bytes, BufferError]

fn buf_write_u8(buf: ByteBuffer, value: UInt8) -> Result[(), BufferError]
fn buf_write_i16_be(buf: ByteBuffer, value: Int16) -> Result[(), BufferError]
fn buf_write_u16_be(buf: ByteBuffer, value: UInt16) -> Result[(), BufferError]
fn buf_write_i32_be(buf: ByteBuffer, value: Int32) -> Result[(), BufferError]
fn buf_write_u32_be(buf: ByteBuffer, value: UInt32) -> Result[(), BufferError]
fn buf_write_i64_be(buf: ByteBuffer, value: Int64) -> Result[(), BufferError]
fn buf_write_u64_be(buf: ByteBuffer, value: UInt64) -> Result[(), BufferError]
fn buf_write_i16_le(buf: ByteBuffer, value: Int16) -> Result[(), BufferError]
fn buf_write_u16_le(buf: ByteBuffer, value: UInt16) -> Result[(), BufferError]
fn buf_write_i32_le(buf: ByteBuffer, value: Int32) -> Result[(), BufferError]
fn buf_write_u32_le(buf: ByteBuffer, value: UInt32) -> Result[(), BufferError]
fn buf_write_i64_le(buf: ByteBuffer, value: Int64) -> Result[(), BufferError]
fn buf_write_u64_le(buf: ByteBuffer, value: UInt64) -> Result[(), BufferError]
fn buf_write_bytes(buf: ByteBuffer, data: Bytes) -> Result[(), BufferError]
fn buf_write_cstring(buf: ByteBuffer, s: String) -> Result[(), BufferError]
fn buf_write_string_prefixed(buf: ByteBuffer, s: String) -> Result[(), BufferError]
fn buf_patch_u16_be(buf: ByteBuffer, offset: Int, value: UInt16) -> Result[(), BufferError]
fn buf_patch_u32_be(buf: ByteBuffer, offset: Int, value: UInt32) -> Result[(), BufferError]
fn buf_patch_u64_be(buf: ByteBuffer, offset: Int, value: UInt64) -> Result[(), BufferError]
fn buf_patch_u16_le(buf: ByteBuffer, offset: Int, value: UInt16) -> Result[(), BufferError]
fn buf_patch_u32_le(buf: ByteBuffer, offset: Int, value: UInt32) -> Result[(), BufferError]
fn buf_patch_u64_le(buf: ByteBuffer, offset: Int, value: UInt64) -> Result[(), BufferError]
```

Notes:

- APIs are pure (no effect declaration required).
- `new_buffer(capacity)` is fixed-capacity; writes past capacity return `Overflow`.
- `new_growable_buffer(initial_capacity, max_capacity)` grows automatically up to `max_capacity`; writes beyond that cap return `Overflow`.
- Legacy `Int` signatures remain compatibility surfaces; additive `_u32` wrappers delegate to the same runtime intrinsics.
- Reads past available bytes return `Underflow` (never panic).
- `buf_read_cstring` requires null-terminated valid UTF-8; invalid payload returns `InvalidUtf8`.
- `buf_read_length_prefixed` expects signed big-endian i32 length; negative lengths return `InvalidInput`.
- `buf_seek` validates bounds (`0 <= position <= length`) and returns `InvalidInput` on invalid positions.
- Conversion boundary policy for `_u32` wrappers is deterministic:
  - `Int -> UInt32` wrapper paths reject negative or >`4294967295` values with `InvalidInput`.
  - `UInt32 -> Int` wrapper paths reject values above runtime `Int` compatibility ceiling (`2147483647`) with `InvalidInput`.
- `buf_close` releases buffer storage explicitly; drop cleanup is idempotent and safe after explicit close.
- unsigned reads/writes (`u16/u32/u64`) use typed `UInt16`/`UInt32`/`UInt64` signatures, and signed variants use `Int16`/`Int32`/`Int64`. Every value of the type can be written and read.
- An unsuffixed integer literal passed to a writer or patch helper takes the parameter's type: `buf_write_u8(buf, 1)`, `buf_write_i16_be(buf, -2)` and `buf_patch_u32_be(buf, 0, 9)` need no `u8`/`i16`/`u32` suffix. `aic check` rejects a literal outside the parameter's range (`buf_write_u8(buf, 256)` and `buf_write_u16_le(buf, -1)` are `E1204`). A narrower integer value widens into the parameter (`buf_write_u16_be(buf, b)` with `b: UInt8`); an `Int` value does not narrow (`E1214`), so convert it first (`buf_position_u32` for a position).
- For explicit unsigned frame-length reads, prefer `buf_read_u32_be` + `buf_read_bytes_u32`; `buf_read_length_prefixed` stays as a signed-compatibility entrypoint.
- Frame-length policy for Wave 5A treats protocol length prefixes as unsigned (`UInt32`) and tracks compatibility wrappers in `docs/numeric-api-adoption-wave5.md` (row `P1`).
- patch helpers (`buf_patch_u*_be/le`) seek-write-restore the cursor for deterministic backfill fields.
- `buf_peek_u8` reads at absolute position without changing cursor state.
- `buf_size` returns total bytes currently stored in the buffer.
- `buf_slice` returns a `ByteBuffer` for a validated sub-range (`start`, `length`) using byte-level slicing.

## `std.crypto`

```aic fragment
enum CryptoError {
    InvalidInput,
    UnsupportedAlgorithm,
    Internal,
}

fn md5(data: String) -> String
fn md5_bytes(data: Bytes) -> String
fn sha256(data: String) -> String
fn sha256_raw(data: String) -> Bytes

fn hmac_sha256(key: String, message: String) -> String
fn hmac_sha256_raw(key: Bytes, message: Bytes) -> Bytes
fn pbkdf2_sha256(password: String, salt: Bytes, iterations: Int, key_length: Int) -> Result[Bytes, CryptoError]

fn hex_encode(data: Bytes) -> String
fn hex_decode(hex: String) -> Result[Bytes, CryptoError]
fn base64_encode(data: Bytes) -> String
fn base64_decode(b64: String) -> Result[Bytes, CryptoError]

fn random_bytes(count: Int) -> Bytes effects { rand } capabilities { rand }
fn secure_eq(a: Bytes, b: Bytes) -> Bool
```

Notes:

- Hash/HMAC/encode/decode functions are pure and deterministic.
- `random_bytes` is the only `std.crypto` API requiring `effects { rand }`.
- `random_bytes` reads the operating system's secure generator (the same source as `std.rand.secure_bytes`) and never falls back to the pseudo-random generator; it returns empty `Bytes` when the source fails. Use `rand.secure_bytes` to get the error instead.
- `secure_eq` is byte-oriented and intended for secret comparisons.
- `hex_decode`, `base64_decode`, and `pbkdf2_sha256` return typed `CryptoError` variants instead of panicking.
- `pbkdf2_sha256` is slow by design. 600,000 iterations take about 0.1 seconds with `-O2` on an Apple processor, whose instructions for SHA-256 it uses. Other processors take about 4 times as long, and a build with `-O0` 2 to 4 times as long as one with `-O2`.
- Reference flow for Postgres MD5 + SCRAM derivations: `examples/crypto/pg_scram_auth.aic`.
- End-to-end secure replay template: `examples/io/postgres_tls_scram_reference.aic`.

## Deterministic Validation Commands

```bash
cargo run --quiet --bin aic -- std-compat
cargo run --quiet --bin aic -- check examples/io/interactive_greeter.aic
cargo run --quiet --bin aic -- check examples/io/tls_connect.aic
cargo run --quiet --bin aic -- check examples/io/postgres_tls_scram_reference.aic
cargo run --quiet --bin aic -- run examples/io/postgres_tls_scram_reference.aic
cargo run --quiet --bin aic -- check examples/data/wave5_migration_buffer_u32.aic
cargo run --quiet --bin aic -- run examples/data/wave5_migration_buffer_u32.aic
cargo run --quiet --bin aic -- check examples/data/wave5_numeric_end_to_end.aic
cargo run --quiet --bin aic -- run examples/data/wave5_numeric_end_to_end.aic
cargo test --locked --test unit_tests unit_wave5d_docs_examples_and_command_policy_markers_are_present
cargo test --locked --test agent_recipe_tests wave5d_numeric_docs_examples_and_ci_policy_are_consistent
cargo run --quiet --bin aic -- explain E2001
```
