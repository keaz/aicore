# IO Examples

This directory contains runnable examples for the current IO runtime surface.
Use these as the canonical entrypoint when checking `std.io`, `std.fs`, `std.env`, `std.proc`, `std.net`, and `std.tls` behavior.

## Index

- Input/output basics: `interactive_greeter.aic`, `interactive_cli.aic`, `terminal_prompt.aic`, `stderr_logging.aic`
- File and byte workflows: `fs_all_ops.aic`, `fs_backup.aic`, `fs_async_await_bridge.aic`, `fs_async_runtime_controls.aic`, `fs_async_tasks.aic`, `async_nested_futures.aic`, `file_processor.aic`, `line_reader.aic`, `binary_file_copy.aic`, `stream_copy.aic`
- Environment and process flows: `env_config.aic`, `env_inspect.aic`, `cli_args.aic`, `run_program.aic`, `process_pipeline.aic`, `subprocess_pipeline.aic`
- Network and server flows: `tcp_echo.aic`, `tcp_echo_client.aic`, `unix_socket.aic` (a control socket for programs on the same computer), `http_exchange.aic` (a server and a client with HTTP over `std.net` only), `tcp_socket_tuning.aic`, `exact_reads.aic` (messages that come in parts), `tls_connect.aic`, `tls_certificate_text.aic`, `tls_server.aic` (each client makes its handshake in a task, so a silent one holds nobody else), `tls_async_submit_wait.aic`, `async_ops_end_themselves.aic`, `tls_policy_defaults.aic`
- Runtime control and resilience: `async_await_submit_bridge.aic`, `async_net_event_loop.aic`, `async_ready_set.aic` (one thread serves many quiet connections), `async_net_worker_pool.aic`, `async_runtime_pressure_gating.aic`, `signal_shutdown.aic`, `worker_pool.aic`, `many_senders_and_receivers.aic`, `maps_in_threads.aic`, `channel_slot_reuse.aic`, `channels_close_themselves.aic`
- Testing and diagnostics: `effect_misuse_fs.aic`, `error_context_chain.aic`, `prod_t1_intrinsics_runtime_smoke.aic`

## Validation

Most examples are runnable with:

```bash
cargo run --quiet --bin liyana -- run examples/io/<example>.aic
```

For examples that depend on a live signal or external environment, check the file-level notes before running them in batch.
