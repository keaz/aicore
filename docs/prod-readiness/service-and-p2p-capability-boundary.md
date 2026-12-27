# Service and P2P Capability Boundary

*For contributors to the compiler.*

This document records the current assessment of AICore's suitability for real-world software such as database-backed REST services and P2P communication systems.

The goal is to keep AICore focused on low-level language/runtime capabilities while leaving protocol stacks, frameworks, and service integrations to external libraries.

## The Rule

The language contains only language features. Nothing that belongs to a library goes into the compiler, the C runtime, `std` or the tools. This is a rule of the project since 2026-12-26; `AGENTS.md` has the form that every change follows.

A part of `std` is basic, and may stay, when one of these is true:

1. The language itself needs it, such as `std.option` or `std.iterator`.
2. A package cannot provide it, because it needs the compiler, the runtime or the operating system, such as `std.net` or `std.fs`.
3. It is a data type or an algorithm that programs of every kind use, such as `std.map` or `std.json`.

Everything else is a package. When a package cannot be written, the missing general feature is the work for the core, not the package.

Some parts are older than the rule. These issues remove them:

| Part | Issue |
|---|---|
| The annotations of a web framework in the compiler, `aic web-gen` (removed) | [#553](https://github.com/keaz/aicore/issues/553) |
| `std.router`, `std.http_server`, `std.http` and their C code (removed; packages [`http`](https://github.com/keaz/aicore-http) and [`routing`](https://github.com/keaz/aicore-routing)) | [#554](https://github.com/keaz/aicore/issues/554) |
| `std.url` and its C code (removed; the package [`http`](https://github.com/keaz/aicore-http) reads URLs) | [#559](https://github.com/keaz/aicore/issues/559) |
| `std.pool`, `std.retry`, `std.secure_errors` (removed; the packages are [`pool`](https://github.com/keaz/aicore-pool) and [`retry`](https://github.com/keaz/aicore-retry)) | [#555](https://github.com/keaz/aicore/issues/555) |
| `std.config`, `std.log` and their C code (removed; the packages are [`config`](https://github.com/keaz/aicore-config) and [`log`](https://github.com/keaz/aicore-log)) | [#556](https://github.com/keaz/aicore/issues/556) |
| `std.args` (removed; the package is [`args`](https://github.com/keaz/aicore-args)), `std.error_context` (removed), the framed reads of `std.net` and `std.tls` (removed), the old functions for tests in `std.concurrent` (removed), `aic release` (removed) | [#559](https://github.com/keaz/aicore/issues/559) |

## Summary

Current repository evidence indicates that AICore already has enough low-level runtime surface on Linux/macOS to support:

- TCP and UDP transport
- DNS lookup and reverse lookup
- TLS transport upgrade and async TLS I/O
- async submit/wait/cancel/poll/wait-many lifecycle
- filesystem, process, environment, time, and randomness APIs
- generic concurrency primitives, from which the package `pool` builds connection pools
- byte-oriented parsing/building and cryptographic helpers
- explicit `extern "C"` FFI for native interop

That means the language/runtime is close to the right abstraction boundary for:

- database client libraries
- HTTP and REST libraries/frameworks
- protocol client/server libraries
- custom TCP/UDP/TLS application protocols
- retry, pooling, and resilience middleware

The remaining language/runtime work should stay focused on foundational substrate, not on shipping high-level product-specific frameworks inside core AICore.

## What Must Stay In The Language / Runtime

These are low-level capabilities that should be available in the language/runtime because external libraries cannot cleanly replace them.

### Core execution model

- deterministic async/await lowering
- scalable async I/O runtime
- bounded concurrency primitives
- typed effect and capability boundaries for `net`, `fs`, `proc`, `env`, `time`, `rand`, and `concurrency`

### Core transport and binary substrate

- TCP sockets
- UDP sockets
- DNS lookup/reverse lookup
- TLS transport and certificate metadata access
- binary-safe `Bytes` and `ByteBuffer` style APIs
- exact byte reads with a time limit or a deadline, and timeout-bounded writes

### Service-operability primitives

- process execution
- reading the environment
- monotonic and wall-clock time
- runtime pressure and backpressure introspection

### Interop substrate

- explicit, typed, low-level FFI
- package/native link configuration

## What Should Stay In Libraries

These are important for real-world software, but they should not become built-in language/runtime responsibilities.

### REST and web stack

- routing frameworks with middleware chains
- request extraction and binding layers
- JSON schema validation, OpenAPI, and endpoint generation
- auth/session middleware
- tracing/logging middleware
- HTTP clients and servers
- HTTP/2, WebSocket, SSE, gRPC, and framework-specific protocols

### Service helpers

- connection and resource pools
- retry policies
- configuration loaders
- loggers

### Database ecosystem

- PostgreSQL client driver
- MySQL client driver
- SQLite wrapper or pure-language adapter
- Redis and Kafka libraries
- ORM or query builders
- migrations and schema tooling
- transaction helpers and repository abstractions

### P2P and advanced networking

- STUN/TURN/ICE logic
- NAT traversal strategies
- application-level peer discovery
- WebRTC/QUIC/SCTP stacks
- gossip, replication, and overlay-network protocols
- message framing, encryption, and protocol codecs above raw transport

### Platform/product integrations

- cloud SDKs
- observability exporters
- service-framework conventions
- deployment-specific runtime adapters

## Current Findings

### Strong enough today for low-level library construction

Repository evidence shows the language/runtime already has the low-level pieces required for external libraries to be built on top:

- `std.net`, `std.tls`, `std.concurrent`, `std.buffer`, `std.crypto`, `std.time`, `std.proc`, and `std.fs`
- runtime-backed async TCP/TLS/fs submit-wait lifecycle
- byte streams with exact reads, which suit protocol implementations
- tasks and channels from which a package builds connection pools for DB/session/channel reuse
- explicit FFI path for native interop when pure-AICore libraries are not enough

### Important distinction: in-tree examples are not the same as shipping libraries

The repository already includes deterministic protocol references such as the PostgreSQL TLS/SCRAM replay example, but those examples are evidence that the substrate is present, not proof that a production database driver ecosystem exists.

That distinction should remain explicit:

- protocol examples and replay contracts can live in-repo as proofs of capability
- production protocol/client frameworks should live as external libraries

### HTTP capability is ahead of the top-level summary

The runtime and tests already cover more than just simple `Content-Length` request handling:

- chunked request decoding exists
- request-body streaming APIs exist
- fixed-length streaming response APIs exist

This is mainly a documentation/support-matrix alignment issue, not a request for more core-language surface.

### Windows support was a substrate-quality concern

The repository previously had conflicting Windows `std.net` support claims.

Some docs described shared backend support and smoke coverage, while others claimed that all `std.net` APIs returned `NetError::Io` on Windows. That was a core runtime support-contract problem, not a library concern.

## Language / Runtime Gaps That Still Need Work

Only the items below should be tracked as core language/runtime work from this assessment.

### 1. Cross-platform runtime support contract for `std.net` service paths

Issue `#393` resolves the documentation/support-contract side of this gap by classifying the current Windows substrate explicitly:

- supported and smoke-backed: TCP loopback plus async accept/recv wait/cancel/shutdown transport flows
- partial but implemented: UDP, DNS, socket-tuning, peer-address, and shutdown-tuning helpers
- typed fallback: unsupported socket-option paths return `NetError::Io`, and invalid-handle misuse remains `NetError::InvalidInput`

The remaining core-runtime gap from this assessment is broader Windows validation depth, especially for native async REST-server execution paths already tracked separately.

## Items Explicitly Not Requested As Core-Language Work

This assessment does not recommend core-language issues for:

- ORM support
- database query DSLs
- REST frameworks
- WebSocket/HTTP2/gRPC built-ins
- Kafka/Redis/Postgres drivers
- P2P overlay/discovery protocols
- NAT traversal stacks
- service middleware

Those should be built as libraries on top of the current and future low-level runtime substrate.

## Related Existing Open Issues

These already cover adjacent runtime work and should not be duplicated:

- `#391` `[ASYNC-READY-T7] Add Windows coverage for native async REST server paths`

## New Issues To Track From This Assessment

The new issues created from this document have now been implemented in the core runtime/documentation branch:

- `#392` `[ASYNC-READY-T8] Scale async runtime beyond the single event-loop worker thread`
- `#393` `[IO-READY-T1] Reconcile and validate the Windows std.net support contract for service libraries`
