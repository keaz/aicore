# Connection Pool Runtime (`std.pool`)

`std.pool` provides a generic connection/resource pool for concurrency-heavy workloads.

Use it for reusable resources like DB client handles, TCP sessions, or expensive authenticated channels.

## API Surface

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

fn new_pool[T](
    config: PoolConfig,
    create: Fn() -> Result[T, PoolError],
    health_check: Fn(T) -> Bool,
    destroy: Fn(T) -> (),
) -> Result[Pool[T], PoolError] effects { concurrency }

fn acquire[T](pool: Pool[T]) -> Result[PooledConn[T], PoolError] effects { concurrency }
fn release[T](conn: PooledConn[T]) -> () effects { concurrency }
fn discard[T](conn: PooledConn[T]) -> () effects { concurrency }
fn pool_stats[T](pool: Pool[T]) -> PoolStats effects { concurrency }
fn close_pool[T](pool: Pool[T]) -> () effects { concurrency }
```

## Agent-Safe Usage Pattern

Prefer explicit callback typing and explicit pool-result typing:

```aic
import std.concurrent;
import std.pool;

struct Conn {
    id: Int,
    healthy: Bool,
}

fn main() -> Int effects { concurrency } capabilities { concurrency } {
    let create_cb: Fn() -> Result[Conn, PoolError] =
        || -> Result[Conn, PoolError] { Ok(Conn { id: 1, healthy: true }) };
    let health_cb: Fn(Conn) -> Bool = |c: Conn| -> Bool { c.healthy };
    let destroy_cb: Fn(Conn) -> () = |c: Conn| -> () { () };

    let pool_result: Result[Pool[Conn], PoolError] = new_pool(
        PoolConfig {
            min_size: 1,
            max_size: 5,
            acquire_timeout_ms: 100,
            idle_timeout_ms: 30,
            max_lifetime_ms: 0,
            health_check_ms: 10,
        },
        create_cb,
        health_cb,
        destroy_cb,
    );

    let pool: Pool[Conn] = match pool_result {
        Ok(p) => p,
        Err(_) => Pool { handle: 0 },
    };

    let acquired: Result[PooledConn[Conn], PoolError] = acquire(pool);
    match acquired {
        Ok(conn) => release(conn),
        Err(_) => (),
    };

    close_pool(pool);
    0
}
```

## Behavioral Guarantees

- Thread-safe manager state updates are guarded by `Mutex`.
- `min_size` is lazily maintained.
- `max_size` is enforced during acquire.
- Idle/lifetime pruning removes expired connections.
- Periodic idle health-check pruning is supported.
- `discard(...)` destroys broken resources instead of returning them to idle.
- `pool_stats(...)` returns current totals for observability.
- `acquire(...)` keeps one request in flight. It waits for that request's reply in
  1 ms steps until `acquire_timeout_ms` steps are used, and sends a new request only
  after the pool answers `MaxSizeReached`. A slow manager therefore never hands out
  extra leases that no caller holds.
- When `acquire(...)` gives up with `Timeout` while its request is still pending, the
  connection the manager later grants for that request goes back to the idle list. A
  timed-out acquire never leaves a connection counted as `in_use`.

## Timing Model

- The manager ages connections once per loop iteration. An iteration waits up to
  1 ms for a request, so `idle_timeout_ms`, `max_lifetime_ms` and `health_check_ms`
  are lower bounds in wall-clock time. On a loaded machine, iterations take longer
  and expiry happens later than the configured value, never earlier.
- `pool_stats(...)` waits up to 20 ms for the manager. If the manager does not
  answer in that time, it returns all-zero stats. Treat `created == 0` on a pool that
  has created connections as "no answer" and ask again.
- Tests and examples that depend on expiry must wait for the observable effect (for
  example, `pool_stats(...).destroyed` increasing), not for a fixed sleep.
  `examples/io/connection_pool.aic` shows this pattern.
- `acquire(...)` succeeds only if the manager answers within `acquire_timeout_ms`
  waits. A loaded machine (for example, parallel test runs) can delay the manager
  thread by more than 30 ms. Tests that expect `acquire(...)` to succeed use a timeout
  of seconds; only tests of the `Timeout` path use a short one. A generous timeout
  costs nothing when the manager answers quickly.

## Channel Usage

- A pool has a manager task. `Pool.handle` is the id of a lock that holds the request
  channel, and all copies of the `Pool` own this lock. When the last copy goes away, the
  channel closes, and the manager destroys every connection and ends.
- `close_pool(...)` closes the pool early, for all copies, and waits for the manager.
  Without it, `destroy` can still run a short time after the last `Pool` is gone. So call
  `close_pool(...)` when the program ends right after that, or when `destroy` must be
  done before the next step.
- A connection that is in use when the pool closes is destroyed too. `release(...)` and
  `discard(...)` do nothing then.
- Every `acquire(...)` round and every `pool_stats(...)` call opens a reply channel,
  which closes itself at the end of the call. A process can make any number of
  these calls.
- When the caller gave up on a reply channel, the manager's late `send` on it fails
  with `Closed` even if a new channel already reuses the slot, so the manager
  reclaims the lease.
- `new_pool(...)` returns `ConnectionFailed` when it cannot start: with an open
  limit (`AIC_RT_LIMIT_CONC_...`), when no task is free, or when more than 4,096
  channels are open at the same time. `acquire(...)` returns `Closed` when it gets
  no reply channel.

## Validation

- Runnable integration example: `examples/io/connection_pool.aic` (expected final line `42`).
- Channel reuse under many pool calls: `examples/io/channel_slot_reuse.aic` (expected final line `42`).
- Execution tests:
  - `exec_pool_ten_workers_share_five_connections_without_leaks`
  - `exec_pool_idle_connections_are_recycled_after_timeout`
  - `exec_pool_discarded_connection_is_replaced`
  - `exec_pool_slow_acquire_reply_does_not_leak_lease`
  - `exec_pool_many_acquire_release_and_stats_calls_do_not_leak`
  - `exec_pool_abandoned_acquire_returns_lease_to_pool`
  - `exec_runtime_pool_churn_sustained_cycles_are_leak_free`
