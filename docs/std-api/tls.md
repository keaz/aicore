# `std.tls`

`std.tls` provides TLS-encrypted transport wrappers over `std.net` TCP handles.

## Types

```aic
import std.bytes;
import std.net;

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

enum TlsVersion {
    Tls12,
    Tls13,
}

type TlsVersionCode = UInt8;
type TlsByteCountU32 = UInt32;
type TlsFrameLengthU32 = UInt32;

struct TlsConfig {
    verify_server: Bool,
    ca_cert_pem: Option[String],
    client_cert_pem: Option[String],
    client_key_pem: Option[String],
    server_name: Option[String],
}

struct TlsStream {
    handle: Int,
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

enum ByteStream {
    Tcp(TcpStream),
    Tls(TlsStream),
}

enum ByteStreamError {
    Net(NetError),
    Tls(TlsError),
}
```

## API

```aic fragment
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

fn byte_stream_from_tcp(stream: TcpStream) -> ByteStream
fn byte_stream_from_tcp_stream(stream: TcpStream) -> ByteStream
fn byte_stream_from_tls(stream: TlsStream) -> ByteStream
fn byte_stream_send(stream: ByteStream, payload: Bytes) -> Result[Int, ByteStreamError] effects { net }
fn byte_stream_send_timeout(stream: ByteStream, payload: Bytes, timeout_ms: Int) -> Result[Int, ByteStreamError] effects { net }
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
fn byte_stream_close(stream: ByteStream) -> Result[Bool, ByteStreamError] effects { net }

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

## Client Example

```aic
module docs.std_api.tls_client;

import std.tls;
import std.bytes;

fn main() -> Int effects { net } capabilities { net } {
    let cfg = default_tls_config();
    match tls_connect_addr("example.com:443", cfg, 3000) {
        Ok(stream) => if true {
            let _sent = tls_send_bytes(stream, bytes.from_string("GET / HTTP/1.0\nHost: example.com\n\n"));
            let _recv = tls_recv_bytes(stream, 1024, 3000);
            let _close = tls_close(stream);
            0
        } else {
            1
        },
        Err(_) => 1,
    }
}
```

## ByteStream Adapter Example

```aic
module docs.std_api.tls_byte_stream;

import std.net;
import std.tls;
import std.bytes;

fn main() -> Int effects { net } capabilities { net } {
    let listener = match tcp_listen("127.0.0.1:0") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let addr = match tcp_local_addr(listener) {
        Ok(v) => v,
        Err(_) => "",
    };
    let client = match tcp_connect(addr, 3000) {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let server = match tcp_accept(listener, 3000) {
        Ok(h) => h,
        Err(_) => return 1,
    };

    // Each byte stream owns its socket and closes it at the end of `main`.
    let near = byte_stream_from_tcp(client);
    let far = byte_stream_from_tcp(server);
    let _sent = byte_stream_send(near, bytes.from_string("ping"));
    let _recv = byte_stream_recv(far, 256, 3000);
    0
}
```

## Upgrade Example (StartTLS-style)

```aic
module docs.std_api.tls_upgrade;

import std.net;
import std.tls;

fn main() -> Int effects { net } capabilities { net } {
    let cfg = default_tls_config();
    match tcp_connect("example.com:443", 3000) {
        Ok(tcp) => match tls_upgrade(tcp, "example.com", cfg) {
            Ok(stream) => match tls_close(stream) {
                Ok(_) => 0,
                Err(_) => 1,
            },
            Err(_) => 1,
        },
        Err(_) => 1,
    }
}
```

## Server Example (many clients)

The loop only accepts connections. Each client makes its handshake in a task of its own, so one that sends nothing holds nobody else. A closure keeps what it holds (`E1327`), so the connection goes to the task through a channel.

```aic
module docs.std_api.tls_server;

import std.concurrent;
import std.fs;
import std.net;
import std.option;
import std.tls;

fn answer(connections: Receiver[TcpStream], config: TlsConfig) -> () effects { net, concurrency } {
    let Ok(connection) = recv(connections) else { return };
    let Ok(client) = tls_accept_stream(connection, config, 5000) else { return };
    let _sent = tls_send(client, "hello");
}

fn main() -> Int effects { net, fs, concurrency, diverge } capabilities { net, fs, concurrency } {
    let Ok(certificate) = fs.read_text("server_cert.pem") else { return 1 };
    let Ok(key) = fs.read_text("server_key.pem") else { return 1 };
    let config = TlsConfig {
        verify_server: false,
        ca_cert_pem: None(),
        client_cert_pem: Some(certificate),
        client_key_pem: Some(key),
        server_name: None(),
    };
    let Ok(listener) = tcp_listen("127.0.0.1:9443") else { return 1 };
    while true {
        let Ok(connection) = tcp_accept(listener, 60000) else { continue };
        let Ok((gives, takes)) = try_buffered_channel::[TcpStream](1) else { continue };
        let _sent = send(gives, connection);
        let _task = try_spawn(|| -> () { answer(takes, config) });
    };
    0
}
```

## Server Example (accept wrapper)

```aic
module docs.std_api.tls_accept;

import std.fs;
import std.net;
import std.tls;

fn none_string() -> Option[String] { None() }

fn main() -> Int effects { net, fs } capabilities { net, fs } {
    // The configuration holds the text of the files, not their paths.
    let Ok(certificate) = fs.read_text("server_cert.pem") else { return 1 };
    let Ok(key) = fs.read_text("server_key.pem") else { return 1 };
    let listener = match tcp_listen("127.0.0.1:9443") {
        Ok(h) => h,
        Err(_) => return 1,
    };
    let cfg = TlsConfig {
        verify_server: false,
        ca_cert_pem: none_string(),
        client_cert_pem: Some(certificate),
        client_key_pem: Some(key),
        server_name: none_string(),
    };
    match tls_accept_timeout(listener, cfg, 1000) {
        Ok(stream) => match tls_close(stream) {
            Ok(_) => 0,
            Err(_) => 1,
        },
        Err(_) => 1,
    }
}
```

## OpenSSL

The TLS runtime is built against the OpenSSL that `pkg-config openssl` reports when `aic` compiles a program. Without it, `aic build`, `aic run` and `aic test` stop with the error `E5040`.

Only a program that can open a TLS connection needs OpenSSL. `aic` follows the calls from `main`, or from the functions of a library that C code can call. When none of them reaches `tls_connect`, `tls_connect_addr`, `tls_connect_timeout`, `tls_connect_with_config`, `tls_upgrade`, `tls_accept`, `tls_accept_timeout` or `tls_accept_stream`, the program has no OpenSSL in it and loads none, also when it imports `std.tls`.

### Where the Program Runs

A program that opens TLS connections needs OpenSSL of the same major version on the computer that runs it. It has no OpenSSL inside, and loads the shared libraries `libssl` and `libcrypto` when it starts. Without them it does not start.

| System | What the computer needs | Show the names |
|---|---|---|
| macOS | The library at the path of the computer that built the program. With Homebrew, this is the same formula, for example `openssl@3`, and the same kind of processor | `otool -L <program>` |
| Linux | The package with `libssl.so.3` for a program that was built with OpenSSL 3 | `readelf -d <program>` |

### Versions

| OpenSSL | Status | Evidence |
|---|---|---|
| 3.x | Supported | CI (`ubuntu-latest`, distro `libssl-dev`; 3.5 when #503 was fixed) and a local macOS run against Homebrew `openssl@3` 3.5.9 |
| 4.x | Supported | Local macOS run against Homebrew `openssl` 4.1.0 |
| 1.1.1 and older | Not tested | |

CI does not pin an OpenSSL version: each runner uses the OpenSSL its image provides. To test a specific version locally, point `pkg-config` and `PATH` at it, for example with Homebrew:

```bash
O3=$(brew --prefix openssl@3)
PATH="$O3/bin:$PATH" PKG_CONFIG_PATH="$O3/lib/pkgconfig" \
  RUST_MIN_STACK=33554432 cargo test --locked --test execution_tests -- --test-threads=1 tls
```

## The Name of the Server

With `verify_server: true`, a client accepts a certificate only when it comes from an issuer that the client trusts and names the server. Each function has the name from another place:

| Function | The certificate has to name |
|---|---|
| `tls_connect_addr` | `config.server_name`, or the host of `addr` when it is `None()` |
| `tls_connect`, `tls_upgrade` | the parameter `hostname` |
| `tls_connect_with_config`, `tls_connect_timeout` | `config.server_name`. When it is `None()`, they return `TlsError::ServerNameMissing`, because they do not know the host of an open connection |

An empty name is `ServerNameMissing` everywhere, and a name that starts with a dot is `ProtocolError`. The server gets the host name in the first message too (SNI), so a server with more than one name can choose the right certificate.

For an IP address, as in `"127.0.0.1:443"`, `"[::1]:443"` or `server_name: Some("::1")`, the certificate needs an IP entry with this address in `subjectAltName`. A DNS entry with the same text does not count, and the server gets no name. When such a server has a certificate for a host name, put this name into `server_name`.

With `verify_server: false`, a client accepts every certificate and needs no name. It sends `server_name` to the server when there is one.

A host name is matched against the certificate's `subjectAltName` DNS entries only (RFC 6125). The subject common name (CN) is never used, on any OpenSSL version. OpenSSL 3.x would fall back to the CN when a certificate has no DNS `subjectAltName`, and OpenSSL 4.1 stopped doing that, so the runtime sets `X509_CHECK_FLAG_NEVER_CHECK_SUBJECT` to give the same result on both. A certificate whose only identity is the CN fails with `TlsError::HostnameMismatch`.

Certificates for local testing therefore need a `subjectAltName`:

```bash
openssl req -x509 -newkey rsa:2048 -sha256 -nodes -days 8 \
  -subj /CN=localhost -addext subjectAltName=DNS:localhost \
  -keyout tls_key.pem -out tls_cert.pem
```

## Operational Notes

- `default_tls_config()` is secure-by-default (`verify_server: true`). It has no `server_name`: use it with `tls_connect_addr`, `tls_connect` and `tls_upgrade`.
- `unsafe_insecure_tls_config(...)` must only be used in explicitly audited scenarios.
- `tls_recv` / `tls_recv_bytes` surface peer EOF/close as `TlsError::ConnectionClosed`; timeout remains the non-close path (`TlsError::Timeout`).
- `tls_recv_exact*`, `tls_recv_framed*` and the functions of `ByteStream` with these names take everything or nothing. A call that fails leaves the bytes that came in the stream, also the length of a frame. So the same call can come again after a `Timeout`, and `tls_recv_bytes` can read the part.
- A stream that the program closed gives `TlsError::ConnectionClosed`. `TlsError::ProtocolError` is for a wrong argument or configuration.
- The time limit of `tls_connect_addr` covers the connection and the handshake together. `tls_accept_timeout` waits that long for a client, and then gives the client the same time for the handshake. `tls_connect_timeout` has a limit for the handshake on an open connection; `tls_connect`, `tls_upgrade` and `tls_connect_with_config` have none.
- `tls_accept` and `tls_accept_timeout` serve one client at a time: while one makes its handshake, or sends nothing, the others wait. A server for more than one client calls `tcp_accept`, and `tls_accept_stream` in a task of the connection. The server example below does that, and so does `examples/io/tls_server.aic`.
- `tls_close` takes the `TlsStream` over. Using it afterwards is `E1277`.
- `TlsStream` also participates in runtime handle cleanup on scope drop (RAII close path).
- `ByteStream` provides protocol-agnostic byte I/O by adapting `TcpStream` and `TlsStream`.
- `tls_send_timeout`/`tls_send_bytes_timeout` enforce timeout-bounded TLS writes.
- TLS write timeout expiry maps to `TlsError::Timeout`.
- TLS async submit/wait wrappers are bytes-first (`tls_async_*`) and require `effects { net, concurrency }`.
- `tls_async_cancel_*` returns `Ok(true)` if cancellation is applied and `Ok(false)` if the operation already completed.
- `tls_async_poll_*` maps pending ops to `Ok(None())` using zero-timeout wait probes.
- `tls_async_wait_many_*` returns the first-ready result with deterministic index selection across arbitrary operation sets.
- `tls_async_wait_any_*` remains a compatibility wrapper over `tls_async_wait_many_*`.
- `tls_async_runtime_pressure` reports slot-backed runtime load snapshots for adaptive orchestration (`queue_depth` mirrors occupied TLS async slots and `queue_limit` mirrors the configured TLS async slot limit).
- Phase-1 fixed-width wrappers (`*_u32`) migrate non-negative byte-count, frame-length, selection-index, and pressure-counter domains.
- `tls_async_wait_int` / `tls_async_wait_string` timeout returns `TlsError::Timeout` while keeping the operation pending for retry.
- `tls_async_cancel_*` causes subsequent waits on the cancelled op to resolve as `TlsError::Cancelled`.
- Re-waiting a consumed TLS async op returns `TlsError::ProtocolError`.
- The last copy of an operation ends it. Data that a receive got already goes back into the stream: [Async Operations End by Themselves](../io-concurrency-runtime.md#async-operations-end-by-themselves).
- Runnable async submit/wait usage example: `examples/io/tls_async_submit_wait.aic`.
- Certificate metadata APIs (`tls_peer_subject`, `tls_peer_issuer`, `tls_peer_fingerprint_sha256`, `tls_peer_san_entries`) provide generic primitives for external pinning/policy libraries.
- `tls_peer_san_entries` returns an empty vector when SAN is absent; unsupported runtime metadata paths map to `TlsError::ProtocolError`.
- Generic metadata pinning scaffold example: `examples/io/tls_metadata_pinning_scaffold.aic`.
- Exact read APIs (`*_recv_exact*`) keep reading until `expected_bytes` is satisfied or the deadline budget is exhausted.
- Framed read APIs (`*_recv_framed*`) decode a 4-byte big-endian length prefix, enforce `max_frame_bytes`, then read the exact payload.
- `tls_version_code` exposes bounded negotiated protocol codes (`12` or `13`), and `tls_version` remains the compatibility enum wrapper.
- Scalar taxonomy artifact for this wave: `docs/io-fixed-width-taxonomy-wave2.md`.
