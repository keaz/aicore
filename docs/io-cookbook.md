# IO Cookbook

*For users of Liyana.*

This cookbook provides deterministic implementation patterns for the current IO runtime.
Use these patterns when writing examples, agent workflows, or production-oriented Liyana programs.

## 1. Interactive Input With Typed Fallbacks

Use `std.io` read APIs and branch on `IoError` instead of panicking.

```liyana
import std.io;

fn read_name() -> String effects { io } capabilities { io } {
    match prompt("Name: ") {
        Ok(value) => value,
        Err(EndOfInput) => "guest",
        Err(InvalidInput) => "guest",
        Err(Io) => "guest",
    }
}
```

Reference: `examples/io/interactive_greeter.liy`.

## 2. File Processing With Handle APIs

Prefer handle APIs for multi-line workflows.

```liyana
import std.fs;

fn process() -> Int effects { fs } capabilities { fs } {
    let Ok(reader) = open_read("in.txt") else { return 1; };
    let first = file_read_line(reader);
    let _line = first;
    let _closed = file_close(reader);
    0
}
```

References:

- `examples/io/file_processor.liy`
- `examples/io/line_reader.liy`

## 2b. Buffered Copy With `stream_copy`

`std.io.stream_copy` copies the bytes, including their line ends, flushes the writer at EOF and returns the count. A TCP read ends when the peer closes the connection or sends nothing for `timeout_ms`. An error can leave part of the data in the destination. After a failed flush the C library may also keep some bytes buffered in stdout or stderr. Retrying the whole copy can duplicate those bytes.

Copies between files and standard streams use up to 64 KiB of private storage per call. A newline on stdin ends a chunk immediately. Output to a terminal can appear while the input is still open. Redirected stdout can stay buffered until the final flush. Cancellation is cooperative between chunks and cannot interrupt a blocked read. Use `io.read_line` to keep a line across later reads. Each successful read returns its own string without the line ending.

On Linux and macOS the copy preserves NUL, CR and LF bytes. Files open in binary mode on Windows too. Windows stdin can translate CRLF in text mode. The runtime puts stdout and stderr in binary mode.

```liyana
import std.io;

fn relay(reader: Reader, writer: Writer) -> Int effects { io } capabilities { io } {
    match stream_copy(reader, writer) {
        Ok(count) => count,
        Err(_) => 0,
    }
}
```

Reference: `examples/io/stream_copy.liy`.

## 3. Tee-Style Logging (stdout + stderr + file)

Use stdout for user-facing status, stderr for operator diagnostics, and `std.fs` for persistent logs.

```liyana
import std.io;
import std.fs;

fn log_once(path: String) -> Int effects { io, fs } capabilities { io, fs } {
    let _appended = append_text(path, "INFO startup\n");
    println_str("INFO startup");
    eprint_str("WARN startup");
    flush_stdout();
    flush_stderr();
    0
}
```

Reference: `examples/io/log_tee.liy`.

## 4. Environment-Driven Config

Use `std.env.get` for optional values and keep defaults local.

```liyana
import std.env;

fn config_token() -> String effects { env } capabilities { env } {
    match get("LIYANA_TOKEN") {
        Ok(value) => value,
        Err(NotFound) => "default-token",
        Err(_) => "default-token",
    }
}
```

Reference: `examples/io/env_config.liy`.

## 5. Subprocess Pipelines

Use `run_program` for one program, `pipe_programs` for several, and the forms with `_with` for a folder, variables, an input or a time limit. No shell reads the arguments, so `file` can be any text.

```liyana
import std.proc;
import std.vec;

fn largest_lines(file: String) -> Result[ProcResult, ProcError] effects { proc, env } capabilities { proc, env } {
    pipe_programs([["sort", "-rn", "--", file], ["head", "-n", "3"]])
}
```

`run`, `run_with` and `pipe_chain` give a text to the shell. Never put text from outside into it. See [Programs and the Shell](io-process-env-path.md#programs-and-the-shell).

Reference: `examples/io/run_program.liy`, `examples/io/subprocess_pipeline.liy`.

## 6. Retry + Timeout

A retry is a loop with a waiting time that grows. `docs/examples/retry-workflow.md` shows it, and names the package that has backoff, a random part and time limits.

## 7. Binary Framing With `std.buffer`

Use `ByteBuffer` for protocol layouts that require endian-aware integers, null-terminated strings, and backpatching.

```liyana
import std.buffer;

fn frame() -> Result[ByteBuffer, BufferError] {
    match new_growable_buffer(32, 512) {
        Err(err) => Err(err),
        Ok(buf) => {
            let write_len = buf_write_i32_be(buf, 0);
            let write_kind = buf_write_u8(buf, 1);
            let write_tag = buf_write_cstring(buf, "msg");
            let end: UInt32 = match buf_position_u32(buf) {
                Ok(value) => value,
                Err(_) => 0u32,
            };
            let patch_len = buf_patch_u32_be(buf, 0, end);
            let _a = write_len;
            let _b = write_kind;
            let _c = write_tag;
            let _d = patch_len;
            Ok(buf)
        }
    }
}
```

Reference: `examples/data/binary_protocol.liy`.

`buf_patch_u32_be` takes a `UInt32` value, so the example reads the position with `buf_position_u32`: an `Int` value does not narrow into a fixed-width parameter (`E1214`). A plain literal needs no suffix: `0` and `1` take the `Int32` and `UInt8` types that `buf_write_i32_be` and `buf_write_u8` declare, and a literal out of that range is rejected by `liyana check` (`E1204`). Reference: `examples/data/buffer_untyped_literals.liy`.

Use `buf_close` when a frame buffer is no longer needed in long-lived workers to release memory eagerly.

## 8. Crypto Patterns (Hashes, HMAC, PBKDF2)

Use byte-level checks for digest validation and prefer typed decode/derive error handling.

```liyana
import std.crypto;
import std.bytes;

fn bytes_or_empty(v: Result[Bytes, CryptoError]) -> Bytes {
    match v {
        Ok(value) => value,
        Err(_) => bytes.empty(),
    }
}

fn scram_seed(password: String) -> Bytes {
    bytes_or_empty(pbkdf2_sha256(password, bytes.from_string("salt"), 4096, 32))
}
```

Reference: `examples/crypto/pg_scram_auth.liy`.

## 9. Platform Caveat Patterns

When cross-platform behavior differs, branch on typed errors.

```liyana
import std.net;

fn connect_or_skip(addr: String) -> Int effects { net } capabilities { net } {
    match tcp_connect(addr, 500) {
        Ok(_) => 1,
        Err(Io) => 0,
        Err(_) => 0,
    }
}
```

Current runtime caveats to account for:

- Windows `std.net`: TCP loopback plus async accept/recv wait/cancel/shutdown client-transport paths are smoke-backed; UDP/DNS/socket-tuning share the backend but are not yet Windows-smoke-backed, and unsupported socket-option paths can surface `NetError::Io`.
- Windows `std.proc`: the functions with a list of arguments are `ProcError::Io`; `spawn`, `run`, `run_with`, `run_timeout`, `pipe`, and `pipe_chain` can surface `ProcError::Io`; `wait`, `kill`, and `is_running` can surface `ProcError::UnknownProcess`.
- Windows `std.signal`: unsupported and returns `SignalError::UnsupportedPlatform`.

## 10. A Server That Goes On After a Panic

Give each connection to a task, and run the work for a request in `panic.catch`. Then a slow client does not stop the others, and a request that panics does not end the server. For HTTP, use the package [`http`](https://github.com/keaz/aicore-http), which does both. Read the settings of the program before it takes requests ([Configuration](config-loading.md)).

```liyana
import std.bytes;
import std.concurrent;
import std.net;
import std.panic;

fn answer(request: Bytes) -> Bytes {
    bytes.concat(bytes.from_string("got "), request)
}

fn talk(stream: TcpStream) -> Int effects { net } capabilities { net } {
    let mut answered = 0;
    while let Ok(request) = tcp_recv(stream, 4096, 5000) {
        let Ok(text) = panic.catch(|| -> Bytes {
            answer(request)
        }) else {
            break;
        };
        let Ok(_) = tcp_send_timeout(stream, text, 5000) else {
            break;
        };
        answered = answered + 1;
    };
    answered
}

fn serve(listener: TcpListener) -> ()
    effects { concurrency, net }
    capabilities { concurrency, net }
{
    while let Ok(stream) = tcp_accept(listener, 60000) {
        let _task = try_spawn(|| -> Int {
            talk(stream)
        });
    };
}
```

Reference: `examples/core/catch_panic.liy` and `examples/io/sockets_close_themselves.liy`.

## 11. TLS Client Handshake + Typed Fallback

Use `std.tls` for encrypted transport and branch on `TlsError`. A program with it needs OpenSSL when `liyana` compiles it.

```liyana
import std.tls;
import std.bytes;

fn tls_connected(stream: TlsStream) -> Int effects { net } capabilities { net } {
    let sent = tls_send_bytes(stream, bytes.from_string("HEAD / HTTP/1.0\n\n"));
    let recv = tls_recv_bytes(stream, 256, 3000);
    let closed = tls_close(stream);
    let _a = sent;
    let _b = recv;
    let _c = closed;
    1
}

fn tls_probe(addr: String, host: String) -> Int effects { net } capabilities { net } {
    let cfg = unsafe_insecure_tls_config(Some(host));
    match tls_connect_addr(addr, cfg, 3000) {
        Ok(stream) => tls_connected(stream),
        Err(ProtocolError) => 0,
        Err(Io) => 0,
        Err(_) => 0,
    }
}
```

Reference: `examples/io/tls_connect.liy`.
Policy: `docs/security-ops/tls-policy.v1.json`.

## 12. One Error Type for Several Modules

Each module of `std` has its own error enum. When a flow uses several of them, give the program an error type of its own and convert to it in one place:

```liyana
import std.buffer;

struct FlowError {
    code: String,
    retryable: Bool,
}

fn from_buffer(err: BufferError) -> FlowError {
    match err {
        InvalidUtf8 => FlowError { code: "BAD_TEXT", retryable: false },
        _ => FlowError { code: "BAD_FRAME", retryable: false },
    }
}

fn first_byte(frame: ByteBuffer) -> Result[UInt8, FlowError] {
    buf_read_u8(frame).map_err(from_buffer)
}
```

Reference: `examples/io/postgres_tls_scram_reference.liy`.

## 13. Postgres TLS/SCRAM Canonical Replay

Use the canonical replay example when implementing production-style secure protocol clients with deterministic failure semantics.

What this flow covers:

- startup/binary framing (`std.buffer`)
- SCRAM proof derivation (`std.crypto`)
- TLS secure-default + unsafe audit path (`std.tls`)
- a second try after an error that can go away, and a time limit (`std.time`)
- one error type for all steps, also for a pool without a free connection

Reference example: `examples/io/postgres_tls_scram_reference.liy`.
Replay artifact: `docs/security-ops/postgres-tls-scram-replay.v1.json`.
