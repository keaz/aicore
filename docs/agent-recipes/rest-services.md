# AI Agent REST Implementation Guide (REST-T9)

*For AI agents that write AICore programs.*

HTTP and routing are packages, not parts of the language:

| Package | Repository | What it has |
|---|---|---|
| `http` | <https://github.com/keaz/aicore-http> | the messages of HTTP/1.1, a server, a client, limits and timeouts, bodies in parts, TLS |
| `routing` | <https://github.com/keaz/aicore-routing> | finds the target for a method and a path |

Both are written in AICore, without intrinsic functions and without C code. Their documents, tests and examples are in their repositories. This guide tells an agent which part of this repository a service uses, and where a change belongs. The former modules `std.http`, `std.http_server` and `std.router` are gone; [HTTP and routing are packages](../io-migration.md#14-http-and-routing-are-packages) has a table with the old and the new calls.

## 1. Non-Negotiable Delivery Rules

- Do not ship stubs/placeholders/dummy branches for issue-complete code paths.
- Do not mark an issue Done until all acceptance criteria are implemented and verified.
- Always run `make ci` before issue closure.
- Align every task with `AGENTS.md` DoD and verification policy.
- Do not add HTTP, routing or the name of a package to `src/`, the C runtime or `std/`. The rule "Language Features Only" in `AGENTS.md` has the details.

## 2. Architecture Map

A service uses these parts of the core. All of them are useful without HTTP.

| Concern | Primary files |
|---|---|
| Sockets and time limits | `std/net.liy`, `src/codegen/generator_net_tls_buffer.rs`, `src/codegen/runtime/part04.c` |
| TLS and `ByteStream` | `std/tls.liy`, `src/codegen/runtime/part04.c` |
| Tasks, channels and locks | `std/concurrent.liy`, `src/codegen/runtime/part03.c` |
| Going on after a panic | `std/panic.liy`, `src/codegen/generator_panic.rs` |
| Bytes, text and JSON | `std/bytes.liy`, `std/string.liy`, `std/json.liy`, `src/codegen/generator_json_regex.rs` |
| Packages and their dependencies | `src/package_loader.rs`, `src/package_workflow.rs` |
| Help for an `import` of a removed module | `REMOVED_MODULES` in `src/std_policy.rs` |
| Implementation notes | `docs/maintainer/ai-agent-implementation.md` |

Machine-checkable file reference set:

<!-- rest-guide:paths:start -->
AGENTS.md
docs/maintainer/ai-agent-implementation.md
scripts/ci/example-results.txt
src/codegen/generator_json_regex.rs
src/codegen/generator_net_tls_buffer.rs
src/codegen/generator_panic.rs
src/codegen/runtime/part03.c
src/codegen/runtime/part04.c
src/package_loader.rs
src/package_workflow.rs
src/std_policy.rs
std/bytes.liy
std/concurrent.liy
std/json.liy
std/net.liy
std/panic.liy
std/string.liy
std/tls.liy
tests/execution_tests.rs
tests/handle_cleanup_tests.rs
tests/panic_catch_tests.rs
<!-- rest-guide:paths:end -->

## 3. Where To Change What

| Change goal | Where | Required coverage |
|---|---|---|
| Reading or writing HTTP, limits, timeouts, status codes | the repository of `http` | its tests, also for messages that it must refuse |
| Patterns and the order of routes | the repository of `routing` | its tests |
| A socket, TLS, a task or a lock behaves wrongly | this repository, `std/*.liy` and the runtime | an execution test without HTTP |
| A package cannot do something | an issue in this repository that names the missing general feature | see below |

When a package needs something that only the compiler, the runtime or the operating system can give, find the general feature that is missing. It has to be useful for packages that have nothing to do with HTTP. The issue names the gap, not the package. An example: `tcp_send_timeout` did not return when the other side stopped reading. The fix is in `std.net`, and every protocol uses it.

### Support Matrix

| Capability | Status | Evidence anchor |
|---|---|---|
| TCP with time limits for connect, accept, send and receive | Supported | `exec_net_tcp_loopback_echo`, `exec_net_tcp_send_timeout_ends_when_nobody_reads` |
| A handshake of TLS in the task of its connection (`tls_accept_stream`) | Supported | `a_silent_client_does_not_hold_a_tls_server` |
| A task that goes on after a panic (`panic.catch`) | Supported | `tests/panic_catch_tests.rs`, `make memory-soak`. Not on Windows and WebAssembly, where a panic ends the program |
| JSON | Supported | `std/json.liy` APIs + execution test `exec_json_roundtrip_and_object_operations` |
| Net async reactor APIs (`async_*`) | Supported | `std/net.liy` + execution tests `exec_net_async_event_loop_multi_connection`, `exec_net_async_wait_many_paths_are_stable` |
| `await` submit bridge for async net handles | Supported | execution test `exec_async_await_submit_bridge_drives_reactor_without_task_spawn` + example `examples/io/async_await_submit_bridge.liy` |
| TLS async reactor APIs (`tls_async_*`) | Supported | Slot-backed runtime reports active and occupied-slot pressure, and execution tests cover timeout/cancel/shutdown/backpressure paths with a local TLS harness |
| Sockets on Windows | Partial | TCP loopback plus async accept/recv wait/cancel/shutdown client-library transport flows (`exec_net_tcp_loopback_echo`, `exec_net_async_wait_negative_paths_are_stable`); UDP/DNS/socket-tuning still lack Windows smoke coverage |

## 4. Deterministic End-To-End Workflow

For a change in this repository:

1. Confirm issue scope and acceptance criteria.
2. Check that the feature is general. If it is about HTTP or routes, it belongs to a package.
3. Add/adjust tests first, in `tests/execution_tests.rs` or the test file of the feature. They use `std.net` and no package.
4. Implement frontend/backend/runtime changes.
5. Add or update runnable examples and give each one a line in `scripts/ci/example-results.txt`.
6. Update documentation (`README.md` and relevant `docs/*.md`).
7. Run `make ci` and the tests of the changed subsystem.

For a change in a package, run the `ci.sh` of its repository. It checks the format, the types, the tests and the examples.

## 5. Diagnostics Cookbook (REST-Focused)

| Code | Typical trigger | Deterministic fix |
|---|---|---|
| `E2100` | `import std.http;`, `import std.http_server;`, `import std.router;` or `import std.url;` | Add the package that the help names to `[dependencies]` in `liyana.toml`, and import its module |
| `E1340` | A handler that runs in `panic.catch` captured a `RefMut` | Keep the state in a `Mutex` |
| `E2001` | A function uses `net`, `io` or `concurrency` without declaring it | Add the effect to the signature |
| `E2005` | A caller in the chain does not declare an effect | Declare it in each caller |
| `E1248` | A `match` on a result of a parser or the network has no arm for `Err` | Cover both `Ok` and `Err` |

## 6. Runnable REST Example Set

The examples of a server, a client and a router are in the repositories of the packages. These examples show the parts of the core that a service uses:

<!-- rest-guide:examples:start -->
sockets_and_tasks examples/io/sockets_close_themselves.liy
messages_in_parts examples/io/exact_reads.liy
json_roundtrip examples/data/config_json.liy
error_paths examples/data/address_parts.liy
going_on_after_panics examples/core/catch_panic.liy
async_event_loop examples/io/async_net_event_loop.liy
async_submit_bridge examples/io/async_await_submit_bridge.liy
<!-- rest-guide:examples:end -->

These are already exercised by CI (`scripts/ci/example-results.txt`), and should remain there.

<!-- docs-test:start -->
liyana check examples/io/sockets_close_themselves.liy
liyana check examples/io/exact_reads.liy
liyana check examples/data/config_json.liy
liyana check examples/data/address_parts.liy
liyana check examples/core/catch_panic.liy
liyana check examples/io/async_net_event_loop.liy
liyana check examples/io/async_await_submit_bridge.liy
<!-- docs-test:end -->

## 7. Agent Task Checklist (Issue Closure Gate)

Before marking any issue Done:

1. Full acceptance criteria implemented in code paths (no placeholders).
2. No HTTP and no router in `src/`, the C runtime, `std/` or the tools.
3. Relevant unit + execution + perf tests added/updated.
4. Example(s) added/updated and wired in CI.
5. Docs updated (this guide + task-specific docs as needed).
6. `make ci` passes locally.
7. Changes committed and pushed.
8. GitHub issue updated with commit hash and verification evidence.
