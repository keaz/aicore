# AI Agent REST Implementation Guide (REST-T9)

This guide is the canonical agent-facing playbook for implementing and extending REST features in AICore.
Use it when adding request parsing, routing, JSON payload handling, async networking, and associated diagnostics/tests.

## 1. Non-Negotiable Delivery Rules

- Do not ship stubs/placeholders/dummy branches for issue-complete code paths.
- Do not mark an issue Done until all acceptance criteria are implemented and verified.
- Always run `make ci` before issue closure.
- Align every task with `AGENTS.md` DoD and verification policy.

## 2. Architecture Map

Use this as the minimum map before changing REST behavior.

| Concern | Primary files |
|---|---|
| Frontend orchestration and package load | `src/driver.rs`, `src/package_loader.rs` |
| Type/effect/contracts validation | `src/typecheck.rs`, `src/effects.rs`, `src/contracts.rs` |
| Runtime lowering and HTTP/async runtime backends | `src/codegen/mod.rs`, `src/codegen/generator_net_tls_buffer.rs`, `src/codegen/runtime/part04.c`, `src/codegen/runtime/part05.c` |
| REST stdlib API surface | `std/http_server.aic`, `std/router.aic`, `std/net.aic`, `std/json.aic`, `std/string.aic`, `std/map.aic` |
| Test coverage | `tests/unit_tests.rs`, `tests/execution_tests.rs`, `tests/e8_perf_tests.rs` |
| Example and CI wiring | `scripts/ci/examples.sh` |
| Cross-epic implementation context | `docs/ai-agent-implementation.md` |

Machine-checkable file reference set:

<!-- rest-guide:paths:start -->
AGENTS.md
docs/ai-agent-implementation.md
scripts/ci/examples.sh
src/codegen/generator_json_regex.rs
src/codegen/generator_net_tls_buffer.rs
src/codegen/mod.rs
src/codegen/runtime/part04.c
src/codegen/runtime/part05.c
src/contracts.rs
src/driver.rs
src/effects.rs
src/package_loader.rs
src/typecheck.rs
std/http_server.aic
std/json.aic
std/map.aic
std/net.aic
std/router.aic
std/string.aic
tests/e8_perf_tests.rs
tests/execution_tests.rs
tests/unit_tests.rs
<!-- rest-guide:paths:end -->

## 3. Where To Change What

| Change goal | Primary files | Required coverage |
|---|---|---|
| New REST stdlib API shape | `std/*.aic` + intrinsic mapping in `src/codegen/mod.rs` | Unit delegate tests + execution behavior test + example |
| HTTP parse/serialize behavior | runtime C in `src/codegen/runtime/` + `std/http_server.aic` | Execution test with malformed and valid requests |
| Route dispatch semantics | `std/router.aic` + router runtime calls in `src/codegen/` | Deterministic route precedence tests + example |
| JSON payload behavior for REST | `std/json.aic` + JSON lowering in `src/codegen/generator_json_regex.rs` (calls), `generator_json_write.rs` and `generator_json_read.rs` (types) | Roundtrip and negative-path execution tests |
| Async REST networking behavior | `std/net.aic` + async runtime in `src/codegen/runtime/` | Multi-connection test + backpressure test + perf gate |

### REST + Async Support Matrix

This matrix captures implementation state as of the current code/tests and should be updated when behavior changes.

| Capability | Status | Evidence anchor |
|---|---|---|
| `std.http_server` synchronous server APIs | Supported | Runtime implementations in `src/codegen/runtime/part05.c` + execution test `exec_http_server_parses_request_and_emits_http11_response` |
| Native async HTTP server APIs (`std.http_server.async_*`) | Supported | request/response I/O now uses dedicated async runtime bindings in `std/http_server.aic` / `src/codegen/runtime/part05.c`, and `async_serve` composes through native async accept/read/write |
| A handler that panics (`serve_requests`, `async_serve`) | Supported | Status 500 with an empty body, and the server goes on: test `a_panic_in_a_request_handler_gives_status_500` in `tests/panic_catch_tests.rs` + example `examples/io/http_server_panic.aic` + `make memory-soak`. Not on Windows, where a panic ends the program |
| Connections with several requests (`serve_requests`) | Supported | Requests that come together, HTTP/1.0, `connection` as a list, `HEAD`, `expect: 100-continue`, idle clients and requests that stop: tests `serve_requests_follows_the_rules_of_a_connection` and `bytes_after_a_request_reach_the_next_read` in `tests/panic_catch_tests.rs` |
| HTTP request parsing breadth | Partial | Parser currently accepts HTTP/1.0 + HTTP/1.1, recognized method set, and bounded receive-loop `Content-Length` body handling in `aic_rt_http_server_read_request` |
| Router dispatch (`exact`, `:param`, trailing `*`, deterministic first-match) | Supported | Runtime router implementation in `part05.c` + execution test `exec_router_matches_paths_params_and_order` |
| JSON helpers used by REST workflows | Supported | `std/json.aic` APIs + execution test `exec_json_roundtrip_and_object_operations` |
| Net async reactor APIs (`async_*`) | Supported | `std/net.aic` + execution tests `exec_net_async_event_loop_multi_connection`, `exec_net_async_wait_many_paths_are_stable` |
| `await` submit bridge for async net handles | Supported | execution test `exec_async_await_submit_bridge_drives_reactor_without_task_spawn` + example `examples/io/async_await_submit_bridge.aic` |
| TLS async reactor APIs (`tls_async_*`) | Supported | Slot-backed runtime reports active and occupied-slot pressure, and execution tests cover timeout/cancel/shutdown/backpressure paths with a local TLS harness |
| REST/async runtime on Windows | Partial | Shared Windows net/async runtime support smoke-backs TCP loopback plus async accept/recv wait/cancel/shutdown client-library transport flows (`exec_net_tcp_loopback_echo`, `exec_net_async_wait_negative_paths_are_stable`); UDP/DNS/socket-tuning still lack Windows smoke coverage, and native async REST-server validation remains primarily non-Windows |

## 4. Deterministic End-To-End Workflow

Follow this sequence for every REST issue:

1. Confirm issue scope and acceptance criteria.
2. Map touched surfaces (stdlib signatures, type/effect checks, codegen/runtime, examples).
3. Add/adjust tests first:
   - `tests/unit_tests.rs` for API delegation/diagnostic checks.
   - `tests/execution_tests.rs` for runtime behavior and error paths.
   - `tests/e8_perf_tests.rs` if performance gates are in scope.
4. Implement frontend/backend/runtime changes.
5. Add or update runnable examples under `examples/io/` or `examples/data/`.
6. Wire examples into `scripts/ci/examples.sh` (check + run paths).
7. Update documentation (`README.md` and relevant `docs/*.md`).
8. Run full verification:
   - `make ci`
   - target-specific tests for the changed subsystem
9. Commit and push.
10. Only after all above: update project status and close issue with evidence.

## 5. Diagnostics Cookbook (REST-Focused)

| Code | Typical trigger | Deterministic fix |
|---|---|---|
| `E1301` | Calling `len(...)` without importing `std.string` | Add `import std.string;` in the source file using `len` |
| `E2001` | REST function performs `net`/`io`/`concurrency` work without declaring effects | Add required effects to function signature |
| `E2005` | Transitive effect missing in caller chain | Propagate effect declaration to calling boundaries |
| `E1248` | Non-exhaustive `Result` match for REST parse/network results | Cover both `Ok` and `Err` branches explicitly |
| `E1270` | Match guard is non-boolean | Ensure guard expression has `Bool` type |
| `E5023` | Guarded match reached backend lowering path | Hoist guard logic outside `match` in codegen-targeted flows |

## 6. Runnable REST Example Set

Required example categories and paths:

<!-- rest-guide:examples:start -->
request_parsing examples/io/http_server_hello.aic
routing examples/io/http_router.aic
json_roundtrip examples/data/config_json.aic
error_paths examples/data/url_http_negative_cases.aic
async_event_loop examples/io/async_net_event_loop.aic
async_http_server examples/io/http_server_async_api.aic
handler_panics examples/io/http_server_panic.aic
async_submit_bridge examples/io/async_await_submit_bridge.aic
<!-- rest-guide:examples:end -->

These are already exercised by CI (`scripts/ci/examples.sh`), and should remain there.

<!-- docs-test:start -->
aic check examples/io/http_server_hello.aic
aic check examples/io/http_router.aic
aic check examples/data/config_json.aic
aic check examples/data/url_http_negative_cases.aic
aic check examples/io/async_net_event_loop.aic
aic check examples/io/http_server_async_api.aic
aic check examples/io/http_server_panic.aic
aic check examples/io/async_await_submit_bridge.aic
<!-- docs-test:end -->

## 7. Agent Task Checklist (Issue Closure Gate)

Before marking any REST issue Done:

1. Full acceptance criteria implemented in code paths (no placeholders).
2. Relevant unit + execution + perf tests added/updated.
3. Example(s) added/updated and wired in CI.
4. Docs updated (this guide + task-specific docs as needed).
5. `make ci` passes locally.
6. Changes committed and pushed.
7. GitHub issue updated with commit hash and verification evidence.
8. Project item moved to Done only after steps 1-7.
