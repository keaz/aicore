# IO Runtime Guide (IO-T6)

*For users of Liyana.*

This guide is the agent-facing entrypoint for the complete IO runtime surface in Liyana.

Use this when building CLI tools, network services, scheduled jobs, and concurrent workers.

## Capability Matrix

| Module | Effects | Primary capabilities | Typical failure model |
|---|---|---|---|
| `std.fs` | `fs` | text/byte read-write, file handles, directories, symlinks, readonly flags, metadata, temp paths, one directory as a value (`Dir`) | `FsError` |
| `std.env` | `env` (+`fs` for cwd/home/temp_dir) | env get/set/remove, args snapshot, host metadata, working directory | `EnvError` |
| `std.secret` | none | passwords and keys that the program erases, see [ADR 0006](../adr/0006-secrets.md) | pure return values, `Option` |
| `std.path` | none | path join/base/dir/ext/absolute checks | pure return values |
| `std.proc` | `proc`, `env` | spawn/wait/kill/is_running/current_pid, run_program/pipe_programs/spawn_program (no shell), run/run_with/run_timeout, pipe/pipe_chain | `ProcError` + exit status |
| `std.net` | `net` | TCP/UDP sockets, DNS lookup/reverse | `NetError` |
| `std.time` | `time` | wall/monotonic clocks, sleep/deadline helpers | deterministic primitives |
| `std.signal` | `proc` | register SIGINT/SIGTERM/SIGHUP handlers, block for shutdown signal | `SignalError` |
| `std.rand` | `rand` | deterministic seeding, random int/range/bool | deterministic when seeded |
| `std.concurrent` | `concurrency` | tasks, structured group/select/timeout helpers, generic `Sender[T]/Receiver[T]` channels, legacy int channel compatibility, int mutex | `ConcurrencyError`, `ChannelError` |

## Effect Boundaries

- Every side-effecting API requires explicit `effects { ... }` declarations.
- Pure functions cannot call IO runtime modules.
- Transitive effects are enforced: if `A -> B -> C`, callers of `A` must declare effects needed by `C`.

## External Client Libraries

- Core runtime modules stay protocol-agnostic and expose generic transport/binary primitives.
- Protocol implementations (HTTP, PostgreSQL, Kafka, Redis and others) are packages, built as external libraries on top of these primitives.

## Resource Lifecycle (RAII Subset)

- Compiler-managed resources (`FileHandle`, `Map[K, V]`, `Set[T]`, `TcpListener`, `TcpStream`, `UdpSocket`, `TlsServer`, `TlsStream`, `ProcHandle`, `ByteBuffer`, `IntMutex`, `IntRwLock`, `Arc[T]`) have one owner, which closes them once: a local, or the value that contains them (a field, `Option`, `Result`, `Vec`, closure, async frame, ...). Locals are cleaned up in reverse lexical order.
- Cleanup also runs on early-exit control flow (`return`, `break`, `continue`, and `?` error propagation).
- A value that holds such a resource moves to its new owner through `let`, assignment, calls that take it over, fields, containers, captures and `return`. The old owner no longer closes it, and using it is `E1277`. See [Ownership of resource handles](../reference/memory.md#ownership-of-resource-handles).
- `Sender`, `Receiver`, `Mutex[T]`, `RwLock[T]`, `Task[T]`, `AtomicInt`, `AtomicBool` and `ThreadLocal[T]` can have many copies, and the last one closes the object. A task without a `Task` runs to its end.
- The end of a `ProcHandle` does not stop the process. Call `kill(process)` for that.
- Concrete `Drop` trait implementations (`trait Drop[T] { fn drop(self: T) -> (); }`) run once, for the owner of the value; such a value moves like one with a resource. The resources in its fields are closed after `drop` returns.

## Platform Caveats

- Linux/macOS: full runtime support for fs/env/path/proc/net/time/rand/concurrency.
- Linux/macOS: `std.signal` supports SIGINT/SIGTERM/SIGHUP registration + blocking waits.
- Windows is [not supported](../release/lts-policy.md#supported-systems), and its CI jobs run only when somebody starts them by hand. `std.proc`, `std.net`, and `std.concurrent` use the shared runtime backend and are validated by Windows CI smoke coverage for proc lifecycle, TCP loopback, async wait failure paths, deterministic worker-pool behavior, and Windows-target `net` lowering smoke.
- Windows `std.net` supported substrate: TCP loopback (`tcp_listen`/`tcp_local_addr`/`tcp_connect`/`tcp_accept`/`tcp_send`/`tcp_recv`/`tcp_close`) plus async accept/recv wait/cancel/shutdown client-transport flows.
- Windows `std.net` partial substrate: UDP, DNS, socket tuning, peer-address, and shutdown-tuning helpers are implemented through the shared runtime backend but are not yet covered by Windows CI smoke; library authors should keep typed `NetError` branches around those paths until broader validation lands.
- Windows `std.net` typed fallback contract: unsupported socket-option paths return `NetError::Io`; invalid-handle/type misuse remains `NetError::InvalidInput`; peer-close still surfaces `NetError::ConnectionClosed`.
- Windows: `std.proc` operations can still surface `ProcError::Io` and `ProcError::UnknownProcess`; branch on typed errors instead of assuming success.
- `std.tls` is supported on builds that compile the OpenSSL-backed TLS runtime; a program that opens TLS connections needs OpenSSL when `liyana` compiles it, and without it `liyana build` stops with `E5040`. Other programs load no OpenSSL.
- Supported OpenSSL versions are 3.x and 4.x (found through `pkg-config openssl`). Host name verification matches `subjectAltName` DNS entries only, never the subject CN, on both versions. See `docs/std-api/tls.md` ("OpenSSL" and "The Name of the Server").
- On supported TLS builds, async pressure snapshots report occupied-slot depth and configured slot limit rather than a separate reactor queue.
- Windows and other non-Linux/macOS targets: `std.signal` returns `SignalError::UnsupportedPlatform`.

### Windows `std.net` Service-Library Contract

| Capability | Windows status | Evidence / notes |
|---|---|---|
| TCP listen/connect/accept/send/recv/close | Supported | Windows CI smoke: `exec_net_tcp_loopback_echo` |
| Async accept/recv wait/cancel/shutdown transport lifecycle | Supported | Windows CI smoke: `exec_net_async_wait_negative_paths_are_stable` |
| Windows-target `net` lowering/build path | Supported | Windows-target smoke: `build_windows_target_allows_net_effect_usage_without_e6007` |
| UDP bind/send/recv/close | Partial | Shared runtime backend exists; not yet covered by Windows CI smoke |
| DNS lookup/lookup_all/reverse | Partial | Shared runtime backend exists; not yet covered by Windows CI smoke |
| Socket tuning, peer-address, and shutdown-tuning helpers | Partial | Shared runtime backend exists; unsupported socket-option paths return `NetError::Io`, invalid-handle misuse remains `NetError::InvalidInput`; not yet covered by Windows CI smoke |

## Quick-Start Templates

### CLI pipeline skeleton

```liyana
import std.io;
import std.fs;
import std.path;
import std.env;

fn main() -> Int effects { io, fs, env } capabilities { io, fs, env } {
    let cwd_path = cwd();
    let _cwd = cwd_path;
    let out_path = join(".", "out.txt");
    let _written = write_text(out_path, "ok");
    print_int(42);
    0
}
```

### TCP loopback service skeleton

```liyana
import std.io;
import std.net;

fn main() -> Int effects { io, net } capabilities { io, net } {
    let listener = tcp_listen("127.0.0.1:0");
    let _listener = listener;
    print_int(42);
    0
}
```

## Runnable Examples (CI-covered)

- Filesystem operations: `examples/io/fs_all_ops.liy`
- Byte stream copy and adapter behavior: `examples/io/stream_copy.liy`
- RAII scope-exit and early-return cleanup: `examples/io/raii_file_cleanup.liy`
- `Drop` trait destructor dispatch on scope-exit and `?`: `examples/io/drop_trait_cleanup.liy`
- CLI file pipeline: `examples/io/cli_file_pipeline.liy`
- Subprocess orchestration: `examples/io/run_program.liy`, `examples/io/subprocess_pipeline.liy`, `examples/io/process_pipeline.liy` (with the shell)
- Networking TCP loopback: `examples/io/tcp_echo.liy`
- A small HTTP exchange over TCP: `examples/io/http_exchange.liy`
- Async worker-pool loopback: `examples/io/async_net_worker_pool.liy`
- Async submit+await bridge (reactor polling): `examples/io/async_await_submit_bridge.liy`
- Graceful shutdown via OS signal: `examples/io/signal_shutdown.liy` (manual signal required)
- Concurrency worker pool: `examples/io/worker_pool.liy`
- A task that answers requests, and ends with the last copy of its channel: `examples/io/tasks_end_by_themselves.liy`
- Generic channel payloads (`String`/`Vec[Int]`/struct): `examples/io/generic_channel_types.liy`
- Generic channel protocol-valid lifecycle: `examples/verify/generic_channel_protocol_ok.liy`
- Generic channel protocol-invalid lifecycle: `examples/verify/generic_channel_protocol_invalid.liy` (expected check failure, `E1277`)
- Structured task group/select/timeout: `examples/io/structured_concurrency.liy`
- Negative effect-enforcement example: `examples/io/effect_misuse_fs.liy` (expected check failure)

Run all IO examples:

```bash
cargo run --quiet --bin liyana -- run examples/io/fs_all_ops.liy
cargo run --quiet --bin liyana -- run examples/io/cli_file_pipeline.liy
cargo run --quiet --bin liyana -- run examples/io/process_pipeline.liy
cargo run --quiet --bin liyana -- run examples/io/tcp_echo.liy
cargo run --quiet --bin liyana -- run examples/io/async_await_submit_bridge.liy
cargo run --quiet --bin liyana -- run examples/io/worker_pool.liy
cargo run --quiet --bin liyana -- run examples/io/generic_channel_types.liy
cargo run --quiet --bin liyana -- run examples/io/structured_concurrency.liy
```

Expected final line for each: `42`.
`examples/io/signal_shutdown.liy` intentionally waits for SIGINT/SIGTERM/SIGHUP, so `make examples-check` type-checks it but the run commands exclude it.

## Deep-Dive Docs

- Network/time/rand API contract: `docs/io-runtime/net-time-rand.md`
- Error model + remediation playbook: `docs/io-runtime/error-model.md`
- Resource lifecycle + long-running service guidance: `docs/io-runtime/lifecycle-playbook.md`
- Pools of connections (a package): `docs/io-runtime/connection-pool.md`
- Retries (a loop or a package): `docs/examples/retry-workflow.md`
- Channel slot reclamation (design and evidence, #500): `docs/maintainer/channel-slot-reclamation.md`; example `examples/io/channel_slot_reuse.liy`
- External protocol integration harness contract: `docs/io-runtime/integration-harness.md`
- FS API contract: `docs/io-filesystem.md`
- Proc/env/path contract: `docs/io-process-env-path.md`
- Concurrency runtime contract: `docs/io-concurrency-runtime.md`
