# Connection Pools

*For users of Liyana.*

A pool of connections is a package, not a part of `std`: <https://github.com/keaz/aicore-pool>. The module was `std.pool` before ([#555](https://github.com/keaz/aicore/issues/555)). An `import std.pool;` is `E2100` now, and its help names the package.

```toml
[dependencies]
pool = { git = "https://github.com/keaz/aicore-pool", tag = "v0.1.0" }
```

```liyana fragment
import pool;
```

The README of the package has the functions, the rules and an example. What a program with `std.pool` has to change is in [Migration](../io-migration.md#15-pools-and-retries-are-packages).

## What the package builds on

The package has no code in the compiler or the runtime. These general parts are enough for a pool, and for every other service with a task of its own:

- A task that owns the state, and a channel for the requests to it (`try_spawn`, `try_buffered_channel`). No lock is necessary, because only the task reads and changes the state.
- A channel for each answer. The request carries its `Sender`. When the caller gives up, it closes the channel, and the task sees `Closed` when it answers.
- `recv_timeout` in the task, so that it can look at time limits when no request comes, with `monotonic_ms` as clock.
- The last copy of a `Sender` closes the channel. So the task ends when nobody can send a request any more, and a program needs no close call.
- Effect variables (`[T, effect E]`), so that the functions that make and end a connection can have effects of their own.

[`examples/io/tasks_end_by_themselves.liy`](../../examples/io/tasks_end_by_themselves.liy) has a small service of this kind, and [`examples/io/channel_slot_reuse.liy`](../../examples/io/channel_slot_reuse.liy) asks a task 1,000 times.
