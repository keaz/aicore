# IO Examples

This directory contains runnable examples for the current IO runtime surface.
Use these as the canonical entrypoint when checking `std.io`, `std.fs`, `std.env`, `std.proc`, `std.net`, and `std.tls` behavior.

## Index

- Input/output basics: `interactive_greeter.liy`, `interactive_cli.liy`, `terminal_prompt.liy`, `stderr_logging.liy`
- File and byte workflows: `fs_all_ops.liy`, `fs_backup.liy`, `fs_async_await_bridge.liy`, `fs_async_runtime_controls.liy`, `fs_async_tasks.liy`, `async_nested_futures.liy`, `file_processor.liy`, `line_reader.liy`, `binary_file_copy.liy`, `stream_copy.liy`
- Environment and process flows: `env_config.liy`, `env_inspect.liy`, `cli_args.liy`, `run_program.liy`, `process_pipeline.liy`, `subprocess_pipeline.liy`
- Network and server flows: `tcp_echo.liy`, `tcp_echo_client.liy`, `unix_socket.liy` (a control socket for programs on the same computer), `http_exchange.liy` (a server and a client with HTTP over `std.net` only), `tcp_socket_tuning.liy`, `exact_reads.liy` (messages that come in parts), `tls_connect.liy`, `tls_certificate_text.liy`, `tls_server.liy` (each client makes its handshake in a task, so a silent one holds nobody else), `tls_async_submit_wait.liy`, `async_ops_end_themselves.liy`, `tls_policy_defaults.liy`
- Runtime control and resilience: `async_await_submit_bridge.liy`, `async_net_event_loop.liy`, `async_ready_set.liy` (one thread serves many quiet connections), `async_net_worker_pool.liy`, `async_runtime_pressure_gating.liy`, `signal_shutdown.liy`, `worker_pool.liy`, `many_senders_and_receivers.liy`, `maps_in_threads.liy`, `channel_slot_reuse.liy`, `channels_close_themselves.liy`
- Testing and diagnostics: `effect_misuse_fs.liy`, `error_context_chain.liy`, `prod_t1_intrinsics_runtime_smoke.liy`

## Validation

Most examples are runnable with:

```bash
cargo run --quiet --bin liyana -- run examples/io/<example>.liy
```

For examples that depend on a live signal or external environment, check the file-level notes before running them in batch.
