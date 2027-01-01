# Memory and Mutability Reference

See also: [Statements](./statements.md), [Expressions](./expressions.md), [Types](./types.md)

This page documents how the compiler manages memory, and the mutability and borrow rules that the type checker (`src/typecheck.rs`) enforces. Code generation (`src/codegen/`) emits the cleanup described here.

In short ([ADR 0002](../adr/0002-ownership-memory-model.md) has the reasons):

- **Data** (`String`, `Vec`, structs of them, ...) can be used any number of times. A copy is O(1), because the copies share storage. A change copies the storage only when another copy still uses it. The storage is freed when its last copy is gone.
- **A value with a resource handle or a `drop` method** has one owner. It moves when something keeps it, and it closes with its owner.
- The compiler finds out where a function only reads a value and where it keeps it. You write no lifetimes, no `clone` and no `free`.
- There is no garbage collector and no pause: every value is freed at a point that follows from the source.

[Limits that stay](#limits-that-stay) lists what the model does not do.

## What is freed, and when

There are two kinds of cleanup.

**Shared values** hold heap storage: `String`, `Bytes`, `Vec`, `Box`, closures, `dyn` values, and every struct, enum, tuple, `Option` and `Result` that contains one of them. Each heap block counts the values that refer to it, and is freed with the last one. This also covers values that sit inside other values, so a `Vec[Entry]` frees the strings of its entries. A copy goes away:

- at the end of the scope of the local that holds it, on every way out of the scope (end of block, `return`, `break`, `continue`, and the early return of `?`)
- when an assignment replaces it: `name = f"{i}";` and `p.name = "x";` free the old value after the new one is computed
- at the end of the statement, when no local holds it: an argument such as `f"{i}"` in `print_str(f"{i}")`, the result of an expression statement, a discarded value, and the parts of `let (a, _) = f();` that `_` skips
- at the end of the right operand of `&&` or `||`, for a temporary in it, because that operand does not always run
- at the end of each turn, for the item of a `for` loop and the locals of a loop body
- when the callee returns, for the parameters that it [takes](#ownership-of-data). A parameter that it only reads stays with the caller
- at the end of the statement, for a local without a `drop` method, closure or `dyn` value in it, when a call that only reads it is its last use. So a large value does not wait for the end of the function
- when the last copy of a closure goes away, for what the closure captured
- when an async frame completes or is dropped, for its captured values, locals and temporaries
- when a handle removes or replaces a stored value, or is closed, for what a `Map`, `Set`, channel, mutex, `RwLock` or `Arc` stores

String literals and other constants are static data. They are not counted and never freed.

**Resource handles** refer to an object of the runtime and have one owner: a local, or a value that a local owns (a struct field, tuple element, `Option`, `Result` or enum payload, `Vec` or `Deque` element, closure capture, async frame, or a value stored in a mutex or `Arc`). The owner closes the handle exactly once, at the moments listed above for shared values. A handle that no local owns, such as the result of the statement `open_map();`, is closed at the end of the statement. [Ownership of resource handles](#ownership-of-resource-handles) says when the owner changes. The types and their close calls:

- `FileHandle`: `aic_rt_fs_file_close`
- `Map[K, V]`: `aic_rt_map_close`
- `Set[T]`: the inner map, through `aic_rt_map_close`
- `TcpListener`, `TcpStream`: `aic_rt_net_tcp_close`
- `UdpSocket`: `aic_rt_net_udp_close`
- `TlsServer`: `aic_rt_tls_server_close`
- `AsyncReadySet`: `aic_rt_net_async_set_close`
- `Secret`: `aic_rt_secret_close`, which erases the bytes first ([ADR 0006](../adr/0006-secrets.md))
- `TlsStream`: `aic_rt_tls_close`
- `ProcHandle`: `aic_rt_proc_close`, which lets the process run on
- `ByteBuffer`: `aic_rt_buffer_close`
- `IntMutex`: `aic_rt_conc_mutex_close`
- `IntRwLock`: `aic_rt_conc_rwlock_close`
- `Arc[T]`: `aic_rt_conc_arc_release`

An `Async[T]` value has one owner too. A future that is never awaited is dropped with its owner, which releases and closes what it captured. So has a value of a type with a `drop` method: its owner runs `drop` exactly once, at the same moments.

**Channels and locks count their owners.** `Sender`, `Receiver`, `Mutex[T]` and `RwLock[T]` are shared values: copies are allowed, also in other threads, and every copy counts. The last `Sender` closes the channel for sending, the last `Receiver` also drops the values that are still in it, and the last `Mutex[T]` or `RwLock[T]` drops the value inside. A `MutexGuard[T]` has one owner and gives the lock back when it goes away. [Channels and Locks Close Themselves](../io-concurrency-runtime.md#channels-and-locks-close-themselves) has the details.

**So do tasks, atomics and thread-locals.** `Task[T]`, `AtomicInt`, `AtomicBool` and `ThreadLocal[T]` are shared values too. A task whose last `Task[T]` goes away runs to its end, and then drops its result. [Tasks, Atomics and Thread-Locals End by Themselves](../io-concurrency-runtime.md#tasks-atomics-and-thread-locals-end-by-themselves) has the details.

**The end of a shared value.** `close_sender`, `close_receiver`, `join`, `join_value`, `join_task` and `cancel_task` use up the variable that they get, because no other call with it makes sense afterwards. Using it again is `E1277`, as for a value that moved:

```liyana error=E1277
import std.concurrent;

fn finish(tx: Sender[Int]) -> () effects { concurrency } {
    let _ = close_sender(tx);
}

fn report(tx: Sender[Int]) -> () effects { concurrency } {
    finish(tx);
    // E1277: 'finish' uses up 'tx'.
    let _ = send(tx, 1);
}
```

A copy that was made before (`let other = tx;`) stays valid, as the copies in other threads do. Its calls return `Closed` or `NotFound`. An element of a `Vec` is not checked, because the compiler does not know the index.

**Cycles.** A channel or lock that holds a copy of itself is never closed: a `Mutex` in the struct that the same mutex protects, or a message in a channel that carries the receiver of this channel. This is a leak and not a memory error. `--check-leaks` reports it with its type. Break the cycle by hand with `close_lock`, `close_rwlock` or `close_receiver`, or by replacing the value in the lock. Other values cannot form a cycle. The usual message with its own reply channel is no cycle.

**And async operations.** `AsyncIntOp`, `AsyncStringOp`, `AsyncFsTextOp`, `AsyncFsBytesOp` and `AsyncFsBoolOp` count their copies as well. The last copy cancels a receive or an accept, and data that a receive got already goes back into the stream. A send and an operation of `std.fs` go on to their end. [Async Operations End by Themselves](../io-concurrency-runtime.md#async-operations-end-by-themselves) has the details.

**What you still end yourself.** Join a task when its work matters, because the program does not wait for tasks when `main` returns. No other type needs a close call. Calling one early is allowed; for a type with one owner it takes the handle over.

**Only `std` makes handles.** The number in a handle belongs to `std`. A program cannot write a literal such as `FileHandle { handle: 0 }`, and it cannot read, change or match the field: each of these is `E2102`. So every handle of a program comes from a function such as `open_read` or `tcp_listen`. After a failure there is no value to go on with: return the `Result`, or leave with `let Ok(file) = open_read(path) else { return 1; };`. The same holds for the memory of a `Vec` (`ptr`, `cap`, and a change of `len`) and for the number of a channel, lock, task or pool.

**One handle in several tasks.** Put it into an `Arc`, and give each task an owner of its own:

```liyana fragment
let shared = try_arc_new(listener)?;
let mine = try_arc_clone(shared)?;
let task = try_spawn(|| -> Int { serve(mine) })?;
```

`serve` takes an `Arc[TcpListener]`, and `let Ok(listener) = arc_get(mine) else { ... };` gives it a name for the listener, which closes when the last `Arc` goes away. The `Arc` keeps the handle, so a call that takes it over, such as `tcp_close` or `proc.wait`, is `E1327`. To hand a handle over for good, start the task with it: `try_spawn_with(stream, |stream| -> () { .. })` gives it to the closure as an argument, and the task owns it then. For a task that runs already, send it through a channel: `recv` returns it to the other task. [`examples/io/shared_listener.liy`](../../examples/io/shared_listener.liy) shows both.

**One connection in several values.** Keep it in a `Mutex[TcpStream]`. Copies of a struct with such a field share the lock, `lock` gives `guard.value` to the functions of `std.net`, and the last copy closes the connection. The recipe [Share One Connection](../agent-recipes/memory-ownership.md#share-one-connection) shows a client with an early close and one without a connection.

There is no such type without a lock for the values of one thread, on purpose. `lock` is the only place where a program can see that another copy closed the connection, and a type without it needs its own check at each use. A second type also makes each library choose, and a client with the wrong one could not go to another task. The price of the lock is small next to a network call, and `effects { concurrency }` tells the caller that the value is shared.

**When the owner goes away while an operation still waits,** for example a receive that `async_tcp_recv_submit` started, the resource closes at once, and no operation waits for ever:

| Operation that waits | It returns |
|---|---|
| `tcp_accept`, `tcp_recv`, `tcp_send` | `ConnectionClosed`, at once |
| `udp_recv_from`, and the async forms of `std.net` | `ConnectionClosed`, within about 50 ms |
| `tls_recv`, `tls_send` | `ConnectionClosed`, at once |
| `proc.wait` | the exit status: the process runs on, and the thread that waits gets the result |
| a file operation | its result, then the file closes |

No operation can reach a resource that was opened later, also when it has the place of the old one in the table of the runtime.

**A panic releases everything on its way.** `drop` methods run, handles close and memory goes back, see [Panics](#panics).

[`examples/core/constant_memory.liy`](../../examples/core/constant_memory.liy) builds strings, vectors, structs and closures 200,000 times and never uses more than a few kilobytes of heap.

### Rules for copies

- A copy is an independent value. No program can observe that two copies share storage, except through speed and memory use.
- A change is made in place when the value has the only reference to its storage, and on a new copy otherwise.
- **Threads.** A value that crosses to another thread is handed over, see [Values that cross threads](#values-that-cross-threads).
- **Last use.** When a value is used for the last time and something keeps it there (a call, a new binding, a field, a container, a closure or a result), the compiler hands the reference over instead of adding one. The only effects are speed and memory use: the value then has a single reference, so the next change is made in place. A closure or `dyn` value is not handed over, because it can contain a value with a `drop` method. That `drop` runs at the end of the scope, as described in [Semantics and Rules](#semantics-and-rules).
- Data cannot form a cycle, so nothing needs a cycle collector. Only a channel or a lock can hold itself, see *Cycles* in [What is freed, and when](#what-is-freed-and-when).
- A C function called through `extern "C"` borrows its arguments: it must not free them or keep the pointer after it returns. A `String` that a C function returns is copied; the C side keeps its own storage.

### Values that cross threads

A copy on another thread is as independent as any other copy. What it costs depends on the way it takes:

| Way | What happens | Cost |
|---|---|---|
| A channel (`send`), a new `Mutex` or `RwLock` (`try_new_mutex`), a task closure (`try_spawn`) | One thread gets the value. Storage that only this value uses goes with it. Storage that another value uses too is copied, so each thread keeps its own. | One walk through the value. Nothing is allocated when it has one owner. |
| `try_arc_new`, and the closure of `try_thread_local` | Several threads read the value. Its storage is marked as shared between threads, also when other values use it. | One walk through the value. Nothing is copied. |
| `arc_get`, `read_lock`, `tl_get` | The result is a value of its own that shares the storage of the stored one. A change on either side makes a copy first, so nobody else sees the change. This includes a `Map` or `Set`, also inside of another value. | The same for every size. The first `read_lock` after a write marks the value. Each `Map` or `Set` in the value gets a handle of its own, and a `Vec`, `Box` or closure with one in it is copied for that. |
| `lock`, `write_lock` | The guard gets the value itself. | The same for every size. |
| The end of a guard (`unlock_guard`, or the end of its scope) | The lock gets the value itself. Elements of a `Vec` that are new or that changed are marked. So is storage that another value uses too, and nothing is copied. | One walk through what changed. The first one goes through the whole value, and so does the next one after an element in the middle came or went, or after the `Vec` got a larger buffer. |

- To send a value without a copy, give the last use of it to `send`: `send(tx, words)` copies nothing when `words` is not read again, and copies its storage when the sender keeps it.
- Change a value of a mutex in its guard, `guard.value = vec.push(guard.value, line);`. The guard is the only owner, so the change is made in place, also when a part of the value is marked. A `push` with one lock for each costs the same for a short and for a long `Vec`. The threads still wait for each other, so for much work give each thread a value of its own and combine them at the end.
- A `Map` or `Set` has one owner, and the storage of its entries is marked as soon as the map takes one of these ways. Entries that come later are marked too. So `insert` and `get` copy nothing, also when several threads use the map.
- The `Map` from `arc_get`, `read_lock` or `tl_get` is another map with the same entries. The first change of one of the two copies the list of its entries, and the keys and values stay shared. To change a map that several tasks see, put it into a `Mutex` or use `write_lock`.
- A guard has one owner, also when its value is plain data: `unlock_guard(guard)` takes it, and every later use of the guard is `E1277`. `guard_set(guard, value)` moves the lock into the guard that it returns. A guard that goes away without `unlock_guard`, for example at a `?`, gives the lock back too. When its value moved out before, the lock closes. The same holds for a part of the value with one owner, such as a map in a field. When the part gets a new value before the guard ends, as in `guard.value.names = set.add(guard.value.names, name);`, the lock opens as usual.
- The reference count of marked storage changes with an atomic operation, and storage keeps its mark until it has one owner again and that owner changes it. All other counts are plain numbers of one thread. A program without threads has no atomic operation.
- The rule for data races: two threads never use the same storage, unless it is marked, and nobody changes marked storage. `liyana run --tsan` checks that.

[`examples/io/shared_values.liy`](../../examples/io/shared_values.liy) sends a list 1,000 times without a copy, reads one list from eight threads, and lets four threads append to one list.

## Ownership of resource handles

A value that contains a resource handle, a future or a value of a type with a `drop` method, directly or in any part, has a single owner. Such a value *moves* where a shared value would be copied, and using it after the move is `E1277`. All other values are shared: they are never moved, and no use of them is an error. This section says "handle" for all three; the rules are the same.

```liyana
import std.io;
import std.map;

struct Cache { name: String, entries: Map[String, Int] }

fn size_of(c: Cache) -> Int { map.size(c.entries) }       // only uses `c`
fn finish(c: Cache) -> () { map.close_map(c.entries); }   // takes `c` over

fn main() -> Int effects { io } capabilities { io } {
    let first = Cache { name: "first", entries: map.new_map() };
    let second = first;             // moves: `first` is E1277 from here on
    print_int(size_of(second));     // `second` stays usable
    if map.size(second.entries) == 0 {
        finish(second);             // moved on this branch, closed at the end of the other
    };
    0
}
```

**What moves a value.** Everything that keeps it:

- `let b = a;`, `b = a;`, `x.f = a;`, `return a` and a tail `a`
- a struct, tuple, enum, `Vec` or other value that is built from it: `Some(a)`, `Holder { m: a }`, `[a]`
- a closure that captures it, also when the closure only reads it
- `await f`, and an argument of an `async fn`
- `for x in a`
- a pattern binding that is itself moved: `match o { Some(m) => finish(m), ... }` moves the payload out of `o`, and `Some(m) => map.size(m)` leaves it there
- an argument of a call that takes it over

**Which calls take an argument over.** The signature does not say it; the body does. A function takes a parameter over when it closes it, stores it, sends it away, or passes it to something that does. Otherwise the function only uses it and the caller stays the owner. So `map.size(m)`, `map.get(m, k)`, `file_write_str(file, text)` and your own `size_of` above leave the argument usable, while `map.close_map(m)`, `vec.push(items, m)` and `finish` take it. Another name for a parameter does not keep it: after `let mine = c;` in `size_of`, the value still belongs to the caller, and closes or runs `drop` there. A change of the value does: see [Changes of a value with one owner](#changes-of-a-value-with-one-owner). A call through a closure or function value takes every argument over. A method call on a `dyn` value takes an argument over when one of the trait's implementations does.

`liyana context --for function map.close_map` prints what a function does with each parameter; [How to see the mode of a parameter](#how-to-see-the-mode-of-a-parameter) lists the other tools. An `E1277` after a call also shows the line in the called function that keeps the value, and the line in the last function when the value goes through several calls:

```text
error[E1277]: use of moved value 'scores'
  --> examples/core/moved_by_call_invalid.liy:21:25
  --> examples/core/moved_by_call_invalid.liy:20:28
      = value moved here, into 'archive'
  --> examples/core/moved_by_call_invalid.liy:14:12
      = 'archive' passes 'scores' to 'finish' here, and the last function of these calls, 'close_map', takes it over
  --> std/map.liy:120:29
      = 'close_map' passes 'm' to 'aic_map_close_intrinsic' here, which takes it over
```

**Results that are the argument.** Some functions return the handle they got: `map.insert(m, k, v)` returns `m`, `fn pass(m) { m }` too. Dropping such a result leaves the argument where it was (`map.insert(m, k, v);` keeps `m`), and keeping it moves the argument (`let n = map.insert(m, k, v);`). A `match` on such a result does not keep it: in `match pass(m) { x => ... }`, `x` is a name for the value in `m`, as in `match m { x => ... }`. So `m` stays usable in the arm, and assigning `m` while `x` is used is `E1277`. Give the result a name first (`let n = pass(m);`) to make it independent of `m`. `set.union(a, b)` returns a new set, so `a` and `b` stay with their owners.

**Names in a `match`.** `x` in `match m { Some(x) => ... }` is a name for the value where it is. When something can put another value there, the name is lost, and its next use is `E1277`: an assignment to `m`, to a part that holds the value or to an element of the vector around it, a `&mut self` method on `m`, a call with `&mut m`, and a closure that changes `m` through a reference. Use `x` before the change.

**Partial moves.** A field, tuple element or payload can move on its own (`let m = holder.m;`). The other parts stay usable and are closed by the original owner. The whole value, and calls that read the moved part, are `E1277` until the part is assigned again (`holder.m = map.new_map();`). A `&mut self` method that gives the part a new value before it reads it can be called in between.

**Values that keep their parts.** Moving a handle out of these is `E1327`:

- a type with a `drop` method, because `drop` needs the whole value
- `self` in a `&mut self` method, unless the method assigns the part again before it returns
- a `Vec` element read with `vec.get`, `first` or `last` (use it in place, or take it out with [`vec.take_at` or `vec.swap_remove`](#taking-values-out-of-a-vec))
- an element of a `Vec` that a variable owns on one path only. After `let p = if known { all[0] } else { [open()] };`, `p` is a name for a vector of `all` on one path, and owns a new vector on the other one. So `p[0]` cannot outlive `p`, as if `p` always owned the vector. Declare `p` in an outer scope, or let the function return `p` and read the element afterwards. After `p = [open()];`, the use of an element from before is `E1277`.
- the old value of a variable or a field that gets a new one. In `node = node.parts[0];`, the old `node` ends, and its parts end with it. Take the part out first: `vec.take_at(node.parts, 0)`. When `node` is only a name, as for a parameter or in `let mut node = tree.parts[0];`, nothing ends, so `node = node.parts[0];` goes on to the next part
- the value inside an `Arc` or thread-local
- a variable that a closure captured, because the closure can run again

**Branches and loops.** The state after `if`, `match`, `&&`, `||` and `?` combines all paths that reach it: a value that moved on one of them is moved. The other paths close it at the end of its scope. A move in a loop body also counts for the next turn, unless the body assigns the variable again or leaves the loop.

#### Changes of a value with one owner

The end of a value has to see its changes: `drop` runs with the parts that the value has then, and the end of a `MutexGuard` stores its `value`. So only the owner changes a value. This holds for a type with a `drop` method and for each type with such a value or a handle in it.

- **A parameter.** A function that changes a parameter through a `let mut` takes it over. The value ends in this function, with the change:

  ```liyana
  import std.concurrent;

  fn add(guard: MutexGuard[Int]) -> () effects { concurrency } capabilities { concurrency } {
      let mut mine = guard;
      mine.value += 1;
  }

  fn count(total: Mutex[Int]) -> () effects { concurrency } capabilities { concurrency } {
      match lock(total) {
          Ok(guard) => add(guard),
          Err(_) => (),
      }
  }
  ```

  The caller cannot use the value after the call (`E1277`). When it has to, let it lend the value: write `guard: RefMut[MutexGuard[Int]]` and call `add(&mut guard)`, or `&mut self` for a method. A function can also return the changed value. The argument then moves into the result, also when the caller drops the result. `guard_set(guard, value)` is such a function: `let _ = guard_set(guard, 1);` stores 1 and gives the lock back.
- **An element, a shared value.** `let k = v[0];` is a name for a value that `v` keeps. A change of `k` would not reach `v`, so `let mut k = v[0]; k.uses = 1;` is `E1327`. Change the element in its place, `v[0].uses = 1`, or take it out with [`vec.take_at` or `vec.swap_remove`](#taking-values-out-of-a-vec). What an `Arc` holds changes only in a `Mutex` or a `RwLock`.
- **A `dyn` value.** It keeps the value in its box. A type with one owner cannot go into a `dyn` value when a method of the trait changes `self` (`E1327`), because each call would start with the old value. Use the value with its own type, or put the part that changes into a `Mutex`.
- **A new value** is not a change: after `mine = other;`, `mine` has a value of its own, and the parameter stays with the caller.
- **A handle of the runtime** has its changes in the runtime: `file_write_str(file, text)` works with any name of the file.
- **Data** has no such rule. A copy of a struct without a handle and without `drop` is a value of its own, and its changes stay in it.

[`examples/core/changed_parameter.liy`](../../examples/core/changed_parameter.liy) shows each way.

**Generic functions.** A generic function that copies a value of its type parameter (`fn twice[T](x: T) -> Vec[T] { [x, x] }`) cannot be called with a type that holds a handle: `E1328`.

**Types with a `drop` method.** The message of each of these errors says which type has the method and which part of the value has that type:

```liyana error=E1277
trait Drop[T] { fn drop(self: T) -> (); }

struct Lease { id: Int }

impl Drop[Lease] { fn drop(self: Lease) -> () { () } }

struct Desk { number: Int, lease: Lease }

fn main() -> Int {
    let first = Desk { number: 1, lease: Lease { id: 7 } };
    let second = first;
    first.number + second.number // E1277: 'Desk' has one owner: its part 'lease' has type 'Lease', which has a `drop` method
}
```

To use a value in two places, pass it to functions that only read it, or read what you need from it before it moves. `impl[T] Drop[Named[T]]` is for all types `Named`. `impl Drop[Named[Int]]` is for this one only, and a `Named[Bool]` is still shared. See [`examples/core/drop_single_owner.liy`](../../examples/core/drop_single_owner.liy).

A `Map` can have values with one owner, and `m[k]` is a name for the value in the map. See [Values with one owner](./maps-and-sets.md#values-with-one-owner). A key of a `Map` and a member of a `Set` cannot have one owner (`E1362`).

## Values that must be ended

A `drop` method ends a value by itself, and always in the same way. Some values need a decision of the program: a transaction is committed or rolled back. `#[must_end(..)]` before a struct or enum names the methods that end a value of it. A way out of a function that forgets such a value is an error:

```liyana
#[must_end(commit, rollback)]
struct Transaction { id: Int, amount: Int }

impl Transaction {
    fn commit(self) -> Int { self.amount }
    fn rollback(self) -> () { () }
    fn add(&mut self, amount: Int) -> () { self.amount += amount; }
}

fn begin(id: Int) -> Result[Transaction, String] {
    if id > 0 { Ok(Transaction { id: id, amount: 0 }) } else { Err("no id") }
}

fn limit(amount: Int) -> Result[Int, String] {
    if amount > 100 { Err("over the limit") } else { Ok(amount) }
}

fn pay(id: Int, amount: Int) -> Result[Int, String] {
    let mut t = begin(id)?;     // nothing to end when `begin` fails
    let allowed = match limit(amount) {
        Ok(value) => value,
        Err(error) => { t.rollback(); return Err(error); }
    };
    t.add(allowed);             // `&mut self`: the value is still open
    Ok(t.commit())
}

fn main() -> Int { if let Ok(paid) = pay(1, 20) { paid - 20 } else { 1 } }
```

With `let allowed = limit(amount)?;` the way out for the error would lose `t`. The help is the code to write:

```text
error[E2025]: 't' is lost here: a 'Transaction' must be ended with `commit` or `rollback`
  --> src/main.liy:20:19
      = this `?` leaves 'pay' when there is an error
  --> src/main.liy:19:5
      = 't' gets its value here
      help: end 't' on this path too: `match limit(amount) { Ok(value) => value, Err(error) => { t.rollback(); return Err(error); } }`
```

**The list.** Each name is a method of the type that takes `self`; anything else in the list is `E2027`. The call takes the value over, so a use afterwards is `E1277`, and the value has [one owner](#ownership-of-resource-handles) everywhere. A method with `&mut self`, and one with `self` that is not in the list, leaves the value open. So a method that returns a changed value (`fn note(self, text: String) -> Transaction`) has to be in the list too: it ends the old value, and the caller gets the duty for the new one. At least one method has to end the value for good: when each of them returns the next value with a duty, no program could use the type, and the list is `E2027`. The help shows the last method of the list, so write the one that gives up there.

**What passes the duty on.** Returning a value, storing it in a field, a `Vec` or an enum, and passing it to a function that [takes it over](#ownership-of-resource-handles). That function then has to end it on all of its paths. A function that only reads its parameter leaves the duty to its caller. When one `impl` of a trait method takes a parameter over, a call through the trait gives the value away, so every `impl` of the method has to end it.

**What loses a value (`E2025`).** The end of a scope, `return`, `?`, `break` and `continue`; a new value in the place of the old one; a statement or `let _ =` that throws a result away; a `match` arm whose pattern gives the value no name, such as `Ok(_)` or `_`; and one path of a function that does not end the value when the others do. A path that panics is no error.

**Values inside of other values.** A tuple, a `Box`, and each struct, enum, `Option`, `Result`, `Vec` or `Deque` with such a value has the duty too, until its parts are ended. `None`, a variant without such a value, `[]` and `vec.new_vec()` have none. A `for` loop over a `Vec` or a `Deque` takes every item, and the body ends it. Leaving the loop early would lose the other items: take them out with `vec.take_at`, which returns the rest, and end the rest after the loop.

**Inside of a listed method**, `self` counts as ended. Its fields do not: a method that ends a value with a transaction in it has to end this transaction. Only a listed method can take the value apart (`E1327`).

**Where nobody can check the end (`E2026`).** The compiler does not guess. It reports a value that goes to one of these places:

| Place | Instead |
|---|---|
| a closure that captures the value, because it can run never or two times | Give the value to the closure as an argument, or make it inside. |
| a `dyn` value | Use the type itself, or a type parameter with the trait as a bound. |
| a function that does not end its argument, used as a value (`run(look)`), because a call through a function value gives the argument away | Use a closure that calls the function and ends the value. |
| a `Task`, a channel, an `Arc`, a lock or a thread-local | End the value in its thread, and send data. |
| a call of an `async fn` that is not awaited at once | Write `await later(t)`. |
| a generic function that drops a value of its type parameter, such as `vec.pop`, `vec.clear` or `unwrap_or` | Use `vec.take_at`, a `for` loop or a `match`. |

A `Map` and a `Set` cannot store such a value (`E1362`), and functions that copy their argument, such as `vec.map_vec` and `vec.sort`, cannot take it (`E1328`).

**No second value.** `#[derive(Clone)]` is `E1360`, because a copy would be a second value to end. So are `Deserialize`, where an error later in the JSON would lose the value, and `Arbitrary`, where nobody ends the values of a property test. A type with a `drop` method cannot have the attribute (`E2027`).

**Panics.** A panic between `begin` and `commit` calls none of the listed methods, and neither does `exit`. The parts of the value are released as always: a handle in it closes, and `drop` methods of its parts run. So a transaction that holds its connection is safe, because the server rolls back when the connection closes. A value without such a part gets no end at all. When an open end would do harm, put a part with a `drop` method into the value.

The attribute changes no generated code. See [`examples/verify/must_end.liy`](../../examples/verify/must_end.liy); [`must_end_invalid.liy`](../../examples/verify/must_end_invalid.liy) and [`must_end_list_invalid.liy`](../../examples/verify/must_end_list_invalid.liy) show the errors.

### States of a value

A type parameter can say in which state a value is. An `impl` block for one state has the methods of this state, and a method that changes the state takes the old value and returns the new one:

```liyana
struct Closed {}
struct Open {}

#[must_end(open, close)]
struct Conn[S] { id: Int }

impl Conn[Closed] {
    fn open(self) -> Conn[Open] { Conn { id: self.id } }
}

impl Conn[Open] {
    fn send(self, x: Int) -> Int { self.id + x }
    fn close(self) -> () { () }
}

fn main() -> Int {
    let conn: Conn[Closed] = Conn { id: 1 };
    let conn = conn.open();
    let sent = conn.send(41);
    conn.close();
    sent - 42
}
```

- **A method in the wrong state** is `E1214`, and the help names the methods that lead to the right one. With `c: Conn[Closed]`, `c.send(1)` gives:

  ```text
  error[E1214]: 'send' is a method of 'Conn[Open]', and 'c' is a 'Conn[Closed]'
        help: call `c.open()` first, which returns a 'Conn[Open]'
  ```

- **The old value after a change of the state** is `E1277`, when the method is in the list. So write `open` into the list too. Without `#[must_end(..)]` the old value stays usable, because nothing says that it is used up.
- **A state has a duty when it has a listed method.** Here a `Conn[Closed]` has one, `open`, and its help shows the whole way: `c.open().close();`. A state without a listed method, such as a `Conn[Done]` that `close` returns, can go away.
- **A method that can fail** returns the value with the error when the caller goes on with it: `fn login(self) -> Result[Conn[Ready], (Conn[Open], String)]`. With only a message in the error, the old value is gone, and the caller has nothing to end.
- **A function for one state** says so in its type: `fn send_all(conn: Conn[Open])`. In `fn show[S](conn: Conn[S])` only the methods of `impl[S] Conn[S]` can be called.

The state is a part of the type, so the compiler has to know it: a variable cannot be open on one path and closed on the other, and a `Vec` has values of one state. A `dyn` value cannot have a duty (`E2026`). Use an enum with one variant for each state where the state is known only at run time.

See [`examples/verify/conn_states.liy`](../../examples/verify/conn_states.liy). [`conn_states_invalid.liy`](../../examples/verify/conn_states_invalid.liy) has calls in the wrong state, and [`conn_protocol_invalid.liy`](../../examples/verify/conn_protocol_invalid.liy) has uses after the end and connections that nobody closes.

## Ownership of data

*Data* is every value that lives in heap blocks and has no handle and no `drop` method in any part: `String`, `Bytes`, `Vec`, `Box`, closures, `dyn` values, and structs, enums and tuples that contain them. Data is shared: using it twice is never an error. The compiler still knows which uses only read a value and which keep it, and it can show where a value gets a second owner. A second owner costs a count now, and it is the reason why a later change of the value may have to copy it.

- **Borrow.** A function borrows a parameter that its body only reads. The caller stays the owner, and the call costs nothing for the value: no count changes. A local name for a part of a value (`let n = user.name;`, a pattern binding, the item of a `for` loop) and a closure that does not leave its scope borrow too, as long as the value they come from stays the same. A local name for a number, a `Bool` or another part without memory of its own is a copy and does not borrow.
- **Take.** A function takes a parameter that its body keeps on some path: returns, stores, captures in a closure that leaves the scope, or passes to a function that takes it. The last use of a value hands it over, without a second owner.
- **Share.** Something keeps a value that is still needed elsewhere. The value gets a second owner.

A name that borrows costs nothing: no count changes when it gets the value or when its scope ends. The compiler decides it for each name, and falls back to an owner of its own when it is not sure:

- **A name for a part of a value** (`let n = user.name;`, `match user { ... }`, `let (a, b) = pair;`) borrows while the value stays as it is. If the value is assigned, changed or handed over while the name is still in use, the name owns its part. So `n` always keeps the value it had at the start.
- **A value of a map** (`let user = users[id];`, `match map.get(users, id) { ... }`) stays in the map, and the name borrows it, with the same rule: when the map changes while the name is in use, the name owns the value. In a map that a second thread can reach, each read makes an owner. See [Reading costs](./maps-and-sets.md#reading-costs).
- **Parts leave one by one.** `User { name: u.name, tags: vec.push(u.tags, t) }` takes both fields out of `u` when nothing reads them later, so `vec.push` changes the vector in place.
- **A new value from the old one.** `v[i] = change(v[i]);`, `rows[i].cells = vec.push(rows[i].cells, x);` and `*r = change(*r);` move the old value into the call, because the statement gives the place a new one. So `change` gets the only owner and works in place. The value gets a second owner, and a change copies it, when the place can still need it:
  - the statement reads the place, or another element of the same `Vec`, after the call got the value
  - `return`, `?`, `break` or `continue` can leave the statement before the place has its new value
  - the two indexes are not written the same way, or the statement changes one of them. Numbers, names, fields, `v.len()` and arithmetic with these are compared, so `v[i + 1] = change(v[i + 1]);` works in place, and `v[f(i)] = change(v[f(i)]);` does not
  - a value around the place has a `drop` method, which needs all of its parts
- **A longer text from the old one.** `t = t + x;` and `t += x;` write behind the old bytes, see [Value semantics of collections](#value-semantics-of-collections).
- **A `match`** takes the payload out of a value that nothing reads later.
- **A `for` loop over a `Vec`** reads the items where they are. When the body keeps an item, the loop hands it over if the vector ends with the loop, and shares it otherwise. A loop that ends with the item that it keeps, as in `return Some(item);` or `found = item; break;`, still reads all the others where they are. A body that changes the vector it goes through still sees the items that were there at the start.
- **A `for` loop over `string.split`** makes one part in each turn, see [Value semantics of collections](#value-semantics-of-collections).
- **A closure** borrows what it captures when it is only called, or passed to a function that only calls it. A closure that is stored, returned or passed on owns its captures.

None of this changes what a program computes. It can show in one place: a closure or `dyn` value can hold something with a `drop` method. When a name only borrows such a value, the `drop` runs when the owner goes away. With `let d = holder.item; ... holder = other;` that is at the assignment if `d` is not used after it, and at the end of the scope of `d` otherwise.

[`examples/core/borrowing_loops.liy`](../../examples/core/borrowing_loops.liy) has loops, names and closures of these kinds, [`examples/core/update_element.liy`](../../examples/core/update_element.liy) has elements that change in place, [`examples/core/growing_text.liy`](../../examples/core/growing_text.liy) has texts that grow, and [`examples/core/loop_over_parts.liy`](../../examples/core/loop_over_parts.liy) has loops over the parts of a text.

A temporary argument that the function only reads, such as `make()` in `show(make());`, is released at the end of the statement. That is also when its `drop` method runs.

Comparing, formatting and hashing (`==`, `<`, `f"{x}"`, `x.debug()`, `x.hash()`) only borrow, and `x.clone()` makes a second owner of data. See [Core Traits](./core-traits.md#memory).

**A call through a closure or function value.** The type does not say what the function does, only what its result can hold. So the type decides, in the same way for a closure, a named function and a method:

- **The function borrows its arguments** when no part of the result has memory of its own: `Bool`, a number, a `Char`, `()`, or a struct or enum of these. `Fn(User) -> Bool` in `vec.count` and `Fn(T, T) -> Bool` in `vec.sort` are such types, so these calls count nothing for the elements. A function that keeps such an argument for itself, as in `|u: User| -> Bool { [u, u].len == 2 }`, gets a second owner there.
- **The function takes its arguments** when the result can hold one of them: `Fn(User) -> String`, or `Fn(Vec[Int], Int) -> Vec[Int]` in `vec.fold_vec`. So `vec.fold_vec(items, [], |out: Vec[Int], x: Int| -> Vec[Int] { out.push(x) })` changes one vector in place.
- **The function takes a value whose end a program can see**, whatever the result is: one with a resource handle or a `drop` method, and one with a channel, a lock, a closure or a `dyn` value in it. A sender that is given to `f: Fn(Sender[Int]) -> Bool` at its last use closes when `f` returns.

An `async fn` takes all of its arguments. A method call on a `dyn` value takes an argument when one implementation does. A C function borrows. In a tail call between functions that call each other, the callee takes what belongs to the frame that ends. The functions of a program that is built as an object file or library own all their parameters, because C code can call them.

[`examples/core/borrowed_parameters.liy`](../../examples/core/borrowed_parameters.liy) has functions of both kinds.

`liyana check --report-shares` lists the shares:

```text
$ liyana check --report-shares examples/core/ownership_shares.liy
check: ok
examples/core/ownership_shares.liy:33:25: 'tags' gets a second owner here: 'vec.push' keeps it, and it is read again at 34:29
    type Vec[String]
shares: 1 place
```

The second part of the line says why the value cannot be handed over:

| Reason in `--json` | Text | Meaning |
|---|---|---|
| `read_again` | `it is read again at 34:29` | A later line, or the next turn of a loop, reads the value. |
| `element` | `its container still holds it` | The value was read out of a `Vec`, an `Arc` or a similar container. |
| `closure` | `the closure around it needs it for its next call` | A closure keeps a value that it captured. |
| `caller` | `it still belongs to the caller` | The value is a part of `&mut self`, of a reference, or of a resource that the function only uses. |
| `drop` | `the value it is part of has a 'drop' method` | `drop` needs the whole value. |
| `scope_end` | `what a closure or 'dyn' value holds is dropped when the scope ends` | The value has a closure or a `dyn` value in it. That is never handed over, see [Rules for copies](#rules-for-copies). |

A share is not a mistake. To avoid one, make the keeping use the last one, or build a new value instead of keeping the old one. The report never claims a borrow that is not certain: what the compiler cannot decide is listed as a share. The report has no effect on the program that is built.

The report lists decisions about owners, and not the work that a program does:

- `text = add(text, word)` in a loop has no share. When `add` is `text + word`, it still allocates a new text and copies the old one in each turn, because `add` only reads its parameter. [`examples/core/hidden_copies.liy`](../../examples/core/hidden_copies.liy) shows this, and `text += word` as the fast way.
- A share can cost nothing: a handle or a closure that the code hands over (`scope_end`), or a generic function that is used with `Int`.
- A value can also get a second owner without a share in the report, for example a closure while it is called.

So `shares: none` does not mean that a function is free of allocations or copies. [ADR 0004](../adr/0004-cost-model.md) has the list of the operations that cost something, and compares it with the shares.

`liyana check --report-ownership` answers the other question: what a function can cost, together with all that it calls. For `add` above it has `allocate` and `copy`, and `--function add` shows the place. See [The Ownership Report](../agent-tooling/ownership-report.md). `liyana diff --ownership` compares two of these reports and says which function got worse, and why. [`liyana run --count-memory`](memory-counts.md) counts what one run of the program did.

### `#[no_share]`

`#[no_share]` before a function or method with a body makes every share in this body an error, `E1372`. The error names what keeps the value, the later use, and the reason of the table above. Use it for a function in which a copy would be too slow. `liyana diff --semantic` reports it as a breaking change when the attribute is gone.

```liyana
import std.vec;

#[no_share]
fn append(lines: Vec[String], line: String) -> Int {
    let before = vec.vec_len(lines);   // read first
    let more = vec.push(lines, line);  // the last use: `lines` is handed over
    vec.vec_len(more) - before
}
```

- Only the body of the function is checked, not the functions it calls.
- The check uses the same analysis as `--report-shares`. What the compiler cannot decide counts as a share.
- An item that leaves its `for` loop, as in `return Some(item);`, gets a second owner, in the same way as `return Some(items[i]);`. To move it, take it out of the vector: `let (found, rest) = vec.take_at(items, i);`.
- On anything else than a function with a body the attribute is `E1373`.

### `#[no_alloc]`

`#[no_alloc]` before a function or method with a body is a promise: a call of it never asks for heap memory. The compiler checks this for the function and for everything that it calls, also in other modules, in `std` and in the C code of the runtime.

```liyana
import std.vec;

struct Reading { sensor: Int, value: Int }

#[no_alloc]
fn sum_of(readings: Vec[Reading], sensor: Int) -> Int {
    let mut sum = 0;
    for reading in readings {
        if reading.sensor == sensor { sum = sum + reading.value; }
    };
    sum
}
```

| In a `#[no_alloc]` function | |
|---|---|
| Reading, arithmetic, `v[i]`, `match`, loops, moving a value, changing a field of the caller through `RefMut` | allowed |
| Giving memory back, and counting owners | allowed |
| A new `Vec`, `String`, `Map` or `Box`, an f-string, a closure that captures something and lives longer than the call that gets it | `E1382` |
| A value that can grow, such as `vec.push`, also when the storage is large enough | `E1382` |
| A change of data that can have a second owner, such as `v[i] = 0`: the change copies the vector first then | `E1382` |
| The end of a value with an unknown depth, such as a tree: the runtime keeps a list of the parts that wait | `E1382` |
| A call of an `async fn`: it asks for memory for the frame. So an `async fn` itself cannot keep the promise | `E1382` |
| A C function, or a function of the system that can ask for memory, such as opening a file | `E1385`, not proven |
| A function value that code outside of the program can make | `E1385`, not proven |

The error stands at the place in the function. The next spans are the calls that lead to the memory:

```text
error[E1382]: `width` is marked `#[no_alloc]`, and it can allocate memory
  --> main.liy:7:16
      = this can run `label`
  --> main.liy:3:33
      = this can ask for memory (`aic_rt_string_format`)
  --> main.liy:5:1
      = this is the promise
```

- **A panic does not count.** The promise is about calls that return, normally or with an error value. [`#[no_panic]`](./contracts.md#a-function-that-never-panics) is the promise about panics. The message of a panic and the `drop` methods that run while it unwinds can ask for memory. The arguments of `panic(..)` run before the panic, so they count. A `drop` method that runs at the normal end of a block counts too.
- **Each instance counts.** A generic function has to keep the promise for each type that the program uses it with. The error names the types. When nothing uses the function, `liyana check` gives the warning `E1385`: there is no code to check. A call in a `#[test]` function is enough.
- **Traits.** The promise belongs to one body. Write it before the method in each `impl`, or before a default body in the trait. A method without a body cannot have it (`E1386`). A call through a trait bound or a `dyn` value counts what the methods of the program can do.
- **The kind of build.** `liyana check`, `liyana run` and `liyana test` judge an executable. In an object file or a library, C code can call the `pub` functions, so each one owns its parameters and gives them back. So `liyana build --artifact lib` judges the function again, and it can refuse one that the check accepts. On `wasm32` the host does the work of the runtime, so each call of the runtime is `E1385`.
- **What it costs.** The compiler makes the code of the whole program for the check. For a small program this is 0.02 s. A program without such an attribute has no extra work.
- The attribute takes no arguments and stands there once (`E1386`). `liyana doc`, `liyana symbols` and the editor show it with the signature, and `liyana diff --semantic` reports a promise that is gone as a breaking change.

`#[no_share]` looks at the values of one body, and it says nothing about memory. [ADR 0004](../adr/0004-cost-model.md) has the operations that count and the limits of the analysis. Examples: [`no_alloc.liy`](../../examples/core/no_alloc.liy) and [`no_alloc_invalid.liy`](../../examples/core/no_alloc_invalid.liy).

### `#[no_copy]`

`#[no_copy]` promises that a call never copies the contents of a value: the letters of a text, the elements of a `Vec`, the entries of a `Map`. The rules of `#[no_alloc]` about panics, instances, traits and the kind of build are the same.

| In a `#[no_copy]` function | |
|---|---|
| Reading a value, moving it on, a second owner: only the count changes | allowed |
| A struct, a tuple or a `Box` with values in it, a field that gets another value | allowed |
| `substring`, `+` on texts, an f-string, a slice such as `v[0..2]` | `E1383` |
| `v[i] = 0`, `vec.push` and `vec.pop`: they copy the `Vec` first when it has a second owner | `E1383` |
| `*b = value` for a `Box`: it makes a new box with the same contents first when the box has a second owner | `E1383` |
| A vector literal with more than one element: it is built like `vec.push` | `E1383` |
| Code that the compiler does not see | `E1385`, not proven |

The compiler does not prove that a `Vec` has one owner, so a change counts also when nobody else has the value. The bytes of a struct that moves from one variable to another do not count.

### `#[no_rc]`

`#[no_rc]` promises that a call changes no count of owners: no value gets a second owner, and none goes away. Use it for the readers inside of a loop where also the work for the counts is too much. The other rules are those of `#[no_alloc]`.

| In a `#[no_rc]` function | |
|---|---|
| Reading a parameter and its parts, moving a parameter into the result | allowed |
| A value that stays in use after something keeps it, such as `(row, row.name)` | `E1384` |
| A `String`, `Vec`, `Box`, handle or closure of the function that ends at the closing `}` | `E1384` |
| A place that gets a new value: the old one goes away | `E1384` |
| A vector literal with more than one element, and `vec.push` | `E1384` |
| A call of an `async fn`: the frame goes away at the end. So an `async fn` itself cannot keep the promise | `E1384` |
| Code that the compiler does not see | `E1385`, not proven |

```liyana
import std.string;

struct Entry { name: String, weight: Int }

#[no_alloc]
#[no_copy]
#[no_rc]
fn is_heavy(entry: Entry, limit: Int) -> Bool {
    entry.weight + string.len(entry.name) > limit
}
```

A function can have all three attributes. Each one is checked alone, so a place can have several errors. Most functions that keep `#[no_alloc]` keep the other two as well. `#[no_copy]` alone is for a function that makes new values of a known size, `#[no_rc]` for one that hands data on without a count. Examples: [`cost_promises.liy`](../../examples/core/cost_promises.liy) and [`cost_promises_invalid.liy`](../../examples/core/cost_promises_invalid.liy).

### `#[allocation_limit]`

`#[allocation_limit(N)]` before a `#[test]` makes the test fail when it requests more than `N` bytes of heap memory. Use it to keep a function cheap after somebody made it cheap.

```liyana
import std.testing;
import std.vec;

fn squares(count: Int) -> Vec[Int] {
    let mut all: Vec[Int] = vec.new_vec_with_capacity(count);
    for number in 0..count {
        all = all.push(number * number);
    };
    all
}

#[test]
#[allocation_limit(80)]
fn test_squares_need_one_block() -> () effects { panic } {
    assert_eq(squares(10).len(), 10);
}
```

**A limit is no proof.** It says something about this one run of the test, with the arguments that the test has. `squares(11)` requests more, and the test does not know it. `#[no_alloc]` is the promise for all arguments, and the only number that it knows is 0. [ADR 0004](../adr/0004-cost-model.md#8-a-limit-in-bytes-is-measured-and-not-proven) has the reasons.

When `squares` starts with `vec.new_vec()`, `liyana test` says:

```text
error[E1388]: the test requested 224 bytes of memory, and its limit is 80
  --> squares_test.liy:14:1
      = most of them come from:
        224 bytes: squares_test.liy:7:15 in `squares`
```

The message has at most three places, those with the most bytes.

What counts:

- The sum of all requests from the start of the test to its end: new blocks with the bytes of their contents, and the new size of each block that grows. Memory that the test gives back is not taken off, so the number is not the largest use at one moment.
- In the [counts of memory operations](./memory-counts.md) this is `allocate.bytes` without `bookkeeping.bytes`, plus `reallocate.bytes`, also for what runs while a panic leaves functions.
- The values of the test itself count too: an f-string for a message, a list with the expected result. `assert_eq` alone requests nothing when it passes.
- Memory of the runtime for itself, such as its tables of tasks, does not count. The work of `liyana test` before and after the test does not count either, nor the output that it keeps.
- Threads and tasks that the test starts count. They have to end before the test: with one that still runs nobody knows the number, and the test fails with `E1389`. When the known bytes are over the limit already, it fails with `E1388` and "at least".

Rules:

- `N` is a number in the attribute, from 0 on. Exactly `N` bytes pass.
- When the test fails for another reason, this reason comes first. `E1388` follows when the test is over its limit too. A test that runs too long or crashes has only its own reason.
- With `#[should_panic]`, the test has to panic, and it has to stay in its limit. A stack overflow or a signal leaves no number, so it is `E1389` there.
- A negative number, a name, text, two attributes on one test and any other place are `E1387`. `liyana check` finds them. On a function that is no test, the help names `#[no_alloc]`.
- `#[property]` cannot have a limit (`E1387`). Each case has other values, so one number would be too high for most cases or too low for some. Write a `#[test]` with the values that matter.
- The number is the same with each optimization level, with `--release`, and on macOS and Linux. It can differ where the program itself does something else, for example with the length of a path or of an environment variable. A new version of `liyana` can change what a function of `std` requests.
- Only the tests with a limit are compiled with the counters, as a program of their own. They run a little slower. The other tests stay as they are. `LIYANA_CHECK_LEAKS`, `LIYANA_ASAN` and `LIYANA_TSAN` have no effect on a test with a limit.
- `liyana test --json` has the numbers in [`allocations`](../cli-contract.md#allocations-of-a-test), also when the test passes. `liyana review` reports a limit that is higher or gone.

Examples: [`allocation_limit.liy`](../../examples/test/allocation_limit.liy) and [`allocation_limit_exceeded.liy`](../../examples/test/allocation_limit_exceeded.liy).

### How to see the mode of a parameter

The mode says whether a function borrows or takes a parameter. No signature has it, and these tools show it for every parameter that is not plain:

- `liyana context --for function <name>`, also for a function of `std`, such as `map.close_map`
- `liyana query` and `liyana symbols`
- the pages of `liyana doc`
- the hover text of `liyana lsp`

`changes` stands there when the function [changes a `Map` or `Set`](#changes-of-a-map-or-set-of-the-caller) of its caller.

For a parameter with one owner, the mode says whether the caller loses the value. For data it says whether a second owner is needed when the caller uses the value again. When the result contains the parameter, as in `map.insert`, a value is only lost when the caller keeps the result. The mode of a trait method covers the implementations in the program. A mode of data describes what the body does, as in the report of the shares; an `async fn` and a call through a function value still take every argument.

`liyana diff --semantic` compares two versions of a program. It reports a parameter that a function takes now and borrowed before, and a share that is new in a function (see [its guide](../agent-tooling/commands/liyana-diff.md#ownership)). The first one is breaking when the caller loses the value. For data it is a cost only.

The mode of a `std` parameter that can hold a value with one owner is part of the API: `liyana std-compat --check` fails when a function takes a parameter that it borrowed before (see [Std Compatibility](../std-compatibility.md)).

## Grammar

```ebnf
let_stmt        = "let" "mut"? ident (":" type)? "=" expr ";"
                | "let" "_" (":" type)? "=" expr ";" ;
borrow_expr     = "&" "mut"? unary_expr ;
```

Assignment to places (`p.x = 1`, `v[i] += 1`) is described in [Statements](./statements.md).

## Changes of a `Map` or `Set` of the caller

A `Map` or `Set` is an object with one owner, so a function that gets one can change it for its caller. The signature has to show such a change. There are two ways:

```liyana
import std.io;
import std.map;

// The call shows the change: `deliver(&mut stock, "pear")`.
fn deliver(stock: RefMut[Map[String, Int]], name: String) -> () { map.insert(*stock, name, 1); }

// Takes the map and gives it back, as `map.insert` does.
fn with(stock: Map[String, Int], name: String) -> Map[String, Int] { map.insert(stock, name, 1) }

fn main() -> Int effects { io } capabilities { io } {
    let mut stock: Map[String, Int] = map.new_map();
    deliver(&mut stock, "pear");
    stock = with(stock, "fig");
    println_int(map.size(stock));
    0
}
```

Every other change of a parameter is `E1378`:

```liyana error=E1378
import std.map;

fn has_stock(stock: Map[String, Int], name: String) -> Bool {
    map.insert(stock, name, 0);     // the caller finds a new entry in its map
    true
}

fn main() -> Int { 0 }
```

```text
error[E1378]: 'has_stock' changes its parameter 'stock', and its signature does not say so
  --> shop.liy:4:16
      = 'insert' changes the map here
      help: when the caller should see the change, write `stock: RefMut[Map[String, Int]]` and call `has_stock(&mut stock, ..)`
      help: or return the changed value: `-> (Map[String, Int], Bool)`
```

- `map.insert`, `map.update`, `map.remove`, `map.clear`, `set.add` and `set.discard` change their first argument, and so does each function that passes its parameter on to one of them. An error after several calls names the last function too.
- The map can be the parameter or a part of it: a field, an element, the payload of an `Option`. Another name (`let n = m;`), a pattern and `Ref[Map[K, V]]` do not hide the change. A `Ref` is for reading.
- `self` is a parameter too. A method that changes a map in its value has `&mut self`, and the call needs a `let mut` name.
- A function that takes the value over can change it before: it closes the map, stores it or sends it away, and the caller cannot use it afterwards.
- A map that the function made is its own business, also a copy such as one from `map.entries`. The caller sees nothing of it, and `let` without `mut` is enough.
- The map in a `Mutex` or a `RwLock` is shared, and the way to it has the effect `concurrency`. That is no `E1378`. The map from `arc_get`, `read_lock` or `tl_get` is a map of its own, and a change of it reaches nobody else.
- A closure can change a map that it captured. Its type then has the effect [`change`](./effects.md#the-effect-change).
- A [contract](./contracts.md#semantics-and-rules) changes no value from outside (`E2002`).

Inside of a closure a captured map cannot be lent with `&mut` (`E1289`). Use a function that takes the map and returns it.

**Traits for `dyn`.** Such a trait cannot have a method with `&mut self` (`E1370`), so a method behind `dyn` cannot change a map in its value. Two ways are left: a `Mutex[Map[K, V]]` in the value, or a type parameter with the trait as bound (`fn fill[S: Store](store: RefMut[S])`) in place of `dyn Store`.

**What the rule does not cover.** A `ByteBuffer` has a position, and `buf_read_u8`, `buf_write_u8` and the other functions of `std.buffer` move it for each owner of a name for the buffer. No signature shows this.

`liyana migrate` repairs older programs: it adds `RefMut`, `&mut` and `let mut`, see [Migration](../security-ops/migration.md#hidden-changes-of-a-map-or-set-mig004). `liyana diag apply-fixes` leaves `E1378` alone, because a change that nobody meant is a fault in the program and not in its signature.

Examples: [`changed_maps.liy`](../../examples/core/changed_maps.liy), [`changed_maps_invalid.liy`](../../examples/core/changed_maps_invalid.liy).

## Value semantics of collections

- `Vec[T]` is a value. Every `std.vec` operation that "changes" a vector (`push`, `pop`, `set`, `insert`, `remove_at`, `reverse`, `append`, `clear`, `reserve`, `shrink_to_fit`, `sort`, ...) returns a new `Vec` and leaves its argument, and every other `Vec` value derived from the same base, unchanged:

```liyana
import std.vec;

fn value_semantics() -> Bool {
    let empty: Vec[Int] = vec.new_vec_with_capacity(8);
    let base = vec.push(empty, 1);
    let a = vec.push(base, 100);
    let b = vec.push(base, 200);
    // a == [1, 100], b == [1, 200], base == [1]
    vec.vec_len(base) == 1 && vec.vec_len(a) == 2 && vec.vec_len(b) == 2
}
```

- Copying a `Vec` (binding it to another name, passing it to a function, storing it in a struct) is O(1): copies share the underlying buffer and add a reference to it, and the runtime never writes buffer slots another value can read.
- Cost model:
  - `push` and `append` on the most recent value of a buffer are amortized O(1) per element. The runtime tracks, per buffer, the largest length any value has claimed (its frontier); a value whose length equals the frontier writes the free slots after it in place. Appending to an older value copies the elements into a new buffer first.
  - There is one exception, which keeps a value from holding itself. A vector whose elements can hold a vector of the same type is copied when another value shares it and a closure, a `dyn` value, a box or an element of a vector holds it. Such elements are closures, `dyn` values, recursive types such as `struct State { past: Vec[State] }`, and types that contain them. In `let before = fs; fs = vec.push(fs, || -> Int { before.len });` each closure therefore keeps a vector of its own, and n such pushes cost O(n²) time and memory. `s.past = vec.push(s.past, s);` does the same.
  - `pop`, removing the last element, and removing the first element (`remove_at(v, 0)`, `take_at(v, 0)`) are O(1) views of the same buffer. `swap_remove` is O(1) for every index when no other value shares the vector.
  - `v[i] = x`, `v[i].f = x` and `v[i] += x` change the element in place, O(1), when no other value shares the buffer, and copy the vector first otherwise.
  - `set`, `insert` (except at the end), and `remove_at` and `take_at` in the middle change the buffer in place when the argument is the last use of a vector that no other value shares, as in `v = vec.set(v, i, x);`: `set` is then O(1). Otherwise they copy the vector first, O(n), because the caller's vector stays as it was. `reverse` always copies.
  - `sort` is stable and uses O(n log n) comparisons at most. The general implementation uses merge sort. On large lists of `Int`, a direct ascending comparison such as `|a: Int, b: Int| -> Bool { a < b }` can use stable byte passes over each half and one final merge. That path takes linear time and a small table of 256 counts. When the argument is the last use of a vector that no other value shares, as in `v = vec.sort(v, less);`, it works in the memory of that vector, and otherwise it copies the vector first. While it runs, it needs one more vector: of the same size for up to 512 elements, and of half the size for more. More than 512 elements that are in order already come back without a copy.
- A list literal `[a, b, c]` asks for one block with room for exactly its elements. `vec.push(vec.push(vec.vec_of(a), b), c)`, written out, starts with room for one element and grows. A list literal that is the value of a `const` is a part of the program and needs no memory ([Constant lists](types.md#constant-lists)).
- A vector that needs more room gets twice as much. When nothing else uses its buffer and the buffer has 16 KB or more, the system gives it another size with `realloc`. Large buffers then stay where they are, or the system moves their pages without a copy. So the old and the new buffer do not need memory at the same time: four million `Int` need 33 MB at the peak on macOS, and 32 MB with a `reserve` before. The elements go to a new buffer, and both need memory during the copy, in these cases:
  - Another value shares the buffer, so the old elements stay in use.
  - The buffer has skipped or removed elements too, for example after `remove_at(v, 0)`.
  - A lock gave the vector back, and its elements hold texts, vectors or boxes.
  - On Linux, the buffer is smaller than 128 KB.
  - On Linux, the program freed a large block before, and another block lies directly behind the buffer. This concerns buffers up to the size of the freed block, 32 MB at most.

  When you know the size, `vec.reserve` or `new_vec_with_capacity` helps in all these cases: a vector that never grows needs no second buffer. `liyana run --count-memory` says for each place [which way a growth took and why](memory-counts.md#why-a-vector-got-another-buffer).
- A buffer is freed with the last `Vec` that uses it. A view that front removal made keeps the whole buffer alive. When the end is full, a push or append can reuse the space at the front. With one owner and enough skipped slots, the elements move to the start of the same buffer. At most two elements move for each slot that was skipped.
- `vec.enumerate` reserves room for the whole input. `vec.zip` reserves room for the shorter input. Both keep the same capacity you would get by pushing the results one by one. Empty results have zero capacity. `vec.map_vec` calls the mapper on the first element before reserving room for the entire result. It keeps the same capacity as repeated pushes. A large reservation can fail before later callbacks run. `vec.filter_vec` grows only when it keeps an item.

- A removal (`pop`, `remove_at`, `take_at`, `swap_remove`) that leaves less than a quarter of a large buffer in use gives the rest back: the elements move to a buffer with room for twice as many. A buffer is large from 1,024 bytes on. The elements move again only after as many pushes as there are elements, or after half of them left, so each removal still costs O(1) on average, and a queue of steady length never moves for this reason. While another value shares the buffer, the vector keeps it. Room that `reserve` or `new_vec_with_capacity` made can go too, so reserve again after a removal. `clear` gives the whole buffer back, so the capacity is 0 after it.
- An element that `pop`, `clear` or `remove_at` removes stays in the buffer as long as another `Vec` shares it: it is freed with the buffer, or when its slot is written again. In `items = vec.pop(items);` the old `items` still shares the buffer during the call, so the popped element goes away with `items`. An element that holds a channel or a lock does not stay: when another `Vec` shares the buffer, the removal copies the vector first, O(n), so the last copy of a `Sender` still closes its channel.
- [`Deque[T]`](../../examples/data/deque_workloads.liy) is built from two `Vec[T]` values and has the same value semantics. When one side is empty, the next pop at that end takes the first element of the other side. With one owner, even alternating `pop_front` and `pop_back` after filling at just one end costs constant time per item on average. `Queue[T]` uses the same operations.
- `String` and `Bytes` operations always produce new values. A text that gets longer keeps its storage when no other value has it:
  - `t = t + x`, `t += x` and an f-string that begins with the variable (`t = f"{t}{x}"`) write the new bytes behind the old ones when nothing else has the text and nothing reads the old one later. The same holds for a field, an element, the contents of a `Box` and the text behind a `RefMut`. When there is no room left, the storage gets twice the size, so n steps cost O(n) and not O(n²), and a text that grew can have up to twice the storage that it needs.
  - A second owner keeps the text that it has. The first step after `let before = t;` copies the text once, and the next ones do not.
  - `+` never takes a text from its caller. A function such as `fn add(text: String, line: String) -> String { text + line }` only reads `text`, so `t = add(t, line);` copies the text in each step. Use `t += line;`, or a function with a parameter `text: RefMut[String]`.
- `string.substring(t, start, end)` and `string.char_at(t, i)` count characters from the start of the text, and read it only up to the part that they return: they cost O(end). To go through all characters of a text, use `char.chars` once, and `string.split` for parts between separators.
- `for line in string.split(text, "\n") { ... }` and `for line in text.split("\n") { ... }` need memory for one part at a time, because no other code can see the list. The loop finds and copies the next part at the start of each turn, and a loop that ends early leaves the rest of the text alone.
  - Each part is a new `String` with a block of its own. It ends with its turn, unless the body keeps it.
  - The loop keeps the text and the delimiter until it ends. A body that changes the variable with the text changes a copy, so the loop still sees the text from its start.
  - Everything else needs the list with all parts: a list with a name (`let lines = string.split(text, "\n");`), an index, a method such as `len()` or `iter()`, an argument, and the result of another function that calls `string.split`. The list has a block for each part, and 24 bytes for the place of the part in the list.
- `Map` and `Set` own their keys and values: `insert` keeps them, and `get`, `keys`, `values` and `entries` return copies that share the heap blocks. A replaced or removed entry is released at once, unless another value shares its blocks. See [Maps and Sets](./maps-and-sets.md#memory).
- A `Map`, `Set`, `ByteBuffer`, file or socket is no value but an object with one owner, so there is no copy that could stay as it was: `map.insert(m, k, v)` changes `m`. A function that does it with the map of its caller [says so](#changes-of-a-map-or-set-of-the-caller). `Map` and `Set` functions that return a map return the same one. A channel or lock is one object for all its copies.

### Taking values out of a `Vec`

`vec.take_at(v, i)` returns the element at `i` and the vector without it, and the order of the others stays. `vec.swap_remove(v, i)` does the same, but the last element moves to the free place. Both work for every element type, also for a handle or a type with a `drop` method, because the element moves out:

```liyana
import std.map;
import std.vec;

fn close_second(maps: Vec[Map[String, Int]]) -> Vec[Map[String, Int]] {
    let (second, rest) = vec.take_at(maps, 1);
    match second {
        Some(m) => map.close_map(m),
        None => (),
    };
    rest
}
```

- The element and the rest have an owner each. When the code ignores one of them (`let (_, rest) = ...`), it ends at that point.
- When the index is out of range, the element is `None` and the vector is complete.
- When another value shares the vector, that value stays as it was: the element is shared, and `take_at` in the middle and `swap_remove` copy the vector first. A vector of handles never has a second owner.
- A `for` loop over the vector, and a name for one of its elements, still see the values from before.

[`examples/core/take_from_vec.liy`](../../examples/core/take_from_vec.liy) shows both functions.

## `Box`

A `Box[T]` ([Types](./types.md#box-and-recursive-types)) is one heap block with a count and the value. It follows the rules of `T`: it is data when `T` is, and it has one owner when `T` has.

- `*b` and a pattern that looks through a box borrow the contents. No count changes, so a function that only reads a tree does no counting at all.
- A part that is kept, as in `Node(left, key, right) => Node(left, key, new_right)`, moves out of the box when the box ends there and nobody shares it. It gets a second owner otherwise.
- A change through `*b` is made in place when the box has one owner. Otherwise the cell is copied first. That copies one cell: its parts get a second owner.
- A function that rebuilds its cells, as in `Cons(value + 1, box.new_box(add(*next)))`, makes a new box for each one and frees the old one. To keep the box, put the result back into it: `let mut rest = next; *rest = add(*rest); Cons(value + 1, rest)`. The contents move into the call, and with one owner no cell is new. For a list this needs an eighth of the instructions, for a search tree a fifth. [`examples/core/box_map_in_place.liy`](../../examples/core/box_map_in_place.liy) has both.
- `insert` on a search tree with a second owner therefore copies the cells on the way to the new key, and the two trees share all others.
- The release of a value goes through its cells one after the other. It needs the same small amount of stack for a list with a million cells as for a short one. So does the walk through a value that crosses to another thread, and a cell that the value holds twice stays one cell there.
- Your own recursive functions do need stack for each level. A call in [tail position](#tail-calls) does not, and neither does a loop: `while let Cons(value, rest) = list { ...; list = *rest; }`.

## References

`&x` lends the place `x` to a `Ref[T]`, which reads the value. `&mut x` lends it to a `RefMut[T]`, which can also change it. A reference is the address of the place, so a function with a `RefMut` parameter changes the value of its caller:

```liyana
import std.io;
import std.vec;

struct Position { x: Int, y: Int }

fn append(items: RefMut[Vec[Int]], item: Int) -> () { *items = vec.push(*items, item); }
fn step(at: RefMut[Position], dx: Int) -> () { at.x += dx; }

fn main() -> Int effects { io } capabilities { io } {
    let mut items = [1];
    let old = items;
    append(&mut items, 2);
    let mut at = Position { x: 0, y: 3 };
    step(&mut at, 5);
    print_int(vec.vec_len(items) + vec.vec_len(old) + at.x);
    0
}
```

You rarely need a `Ref`. A function that only reads a parameter borrows it already ([How to see the mode of a parameter](#how-to-see-the-mode-of-a-parameter)), so `fn total(items: Vec[Int])` costs the same as `fn total(items: Ref[Vec[Int]])`. Use `RefMut` for a function that changes a value of its caller, and `&mut self` for a method that does.

What can be lent:

- A local name, a parameter, a constant, and a field, a tuple element, the contents of a box or an element of a `Vec` in one of them: `&x`, `&p.x`, `&t.0`, `&*b`, `&*r`, `&v[i]`, `&mut team.users[i].name`. Anything else is `E1268`: give the value a name first. An entry of a `Map` and a slice `v[a..b]` have no place of their own.
- `&mut` needs a `let mut` binding, `self` in a `&mut self` method, or a `RefMut` (`E1267`).
- `&mut` of a part of a struct with an `invariant` is `E1335`: an assignment and a `&mut self` call check the invariant, and a change through the reference could not. Lend the whole struct.
- `&mut v.len` is `E2102`, as `v.len = 3` is: only `std` changes the length of a `Vec`. `&v.len` is fine.

A borrow ends at the last use of the reference, not at the end of its scope:

- As long as a reference is used later, nothing may change its place: no assignment (`E1265`), no `&mut` (`E1263`), no move (`E1278`). The place may not end either (`E1334`).
- The place can be a name for a value that a `Vec` owns, as `x` in `let x = v[0]; let r = &x;`. After `v[0] = other;`, the value is gone, and the use of `r` is `E1277`, as the use of `x` is.
- As long as a `RefMut` is used later, nothing else may read the place (`E1264`).
- Two places overlap when one is a part of the other. `&mut p.x` and `&mut p.y` do not.
- A change in a `Box` concerns every reference into the box, also one to another part: after `let n = &(*b).name;`, the change `(*b).size = 1;` ends the borrow of `n`. The box can get a cell of its own for the change. Several `RefMut`s to different parts of one box can be used together, because the first one has given the box its own cell.
- The compiler does not know the numbers in `v[i]` and `v[j]`, so all elements of a vector count as one place. `swap(&mut v[0], &mut v[1])` is `E1263`: read the values first, `let old = v[0]; v[0] = v[1]; v[1] = old;`. As in a box, a change of one element concerns every reference into the vector.
- The use of a closure is a use of the references that it captured. Use a copy of a `RefMut` for the last time before the first one is used again.
- A closure that captured a `RefMut` and only reads through it counts as a `Ref`. So other code can read the place between two calls of the closure, but not change it. The closure has the whole reference, also when it uses only `r.name`. When some path in the closure changes the place, or passes the `RefMut` on, all of the closure counts as a `RefMut`.
- In a call, an argument may not stay in a place that the same call changes: `append_all(&mut v, v)` is `E1333`. A number is copied, and a computed value is a new one, so `append(&mut v, vec.vec_len(v))` is fine. An element is fine too, also as the receiver of a method or with a closure that changes the vector: in `replace(v[0], &mut v)`, the call keeps the old element until it returns. A map in it stays open, and a `drop` method runs after the call.

A reference is a parameter or a local name and nothing else. `E1332` reports each way in which it could get away from its place:

- stored in a field, a payload, a tuple or a container, or returned
- used as a type argument: `id(&x)` for `fn id[T](x: T)`
- captured by a closure that is returned, stored, or kept by the called function. A closure that is only called can use the references around it, also to change a value: `each(items, |n: Int| -> () { *sum = *sum + n; })`
- used on both sides of an `await`, or a parameter of an `async fn`. The frame of the function can be in another place, and in another thread, after the `await`. Borrow again there.
- given to another thread

The help names the value type to use. A copy of a value is cheap: it shares the storage.

Memory:

- A change through a `RefMut` keeps the [value semantics](#value-semantics-of-collections): what shares storage with the place does not see it. The storage is copied before the first change when it has a second owner, and later changes work in place. The contents of a box get their own cell when `&mut *b` is taken, and a vector its own elements when `&mut v[i]` is taken.
- The index in `&v[i]` is checked when the reference is made. An element that does not exist stops the program with `index_out_of_bounds{op:index}`.
- What a reference names belongs to its owner, and the end of a reference releases nothing. For a value with one owner, `*r` is only a name for the value in its place, also as the result of a function such as `fn current(r: Ref[Job]) -> Job { *r }`. The caller can read it. To keep it is `E1327`, and to use it after the owner gave the value up is `E1277`. `*r = value` releases the old value, and runs its `drop`.
- A value with one owner does not move out from behind a reference (`E1327`), except in the statement that gives the same place a new value: `*m = map.insert(*m, k, v);`, `r.job = next(r.job);`, `*slot = match *slot { Some(job) => Some(next(job)), None => None };`. The place is empty until the statement ends:
  - A second use of the place in between is `E1277`, also through a call, a closure or another reference.
  - The code cannot leave the statement in between with `return`, `?`, `break` or `continue` (`E1327`). Compute what can leave before the statement. A panic can leave it: the owner then releases an empty place, and nothing is released twice.
  - The reference cannot get another place in between (`E1327`): the new value would go there.
  - An element of a vector does not count as such a place, and neither does a part of a type with a `drop` method. Change it with a function that gets `&mut v[i]`, or take it out with `vec.take_at`.

Examples: [`references.liy`](../../examples/core/references.liy), [`change_behind_reference.liy`](../../examples/core/change_behind_reference.liy), [`element_references.liy`](../../examples/core/element_references.liy), [`references_invalid.liy`](../../examples/core/references_invalid.liy).

## Semantics and Rules

- Bindings are immutable by default.
- Reassignment requires `let mut` at declaration time.
- `&x` and `&mut x` lend a place: see [References](#references). There is no syntax for lifetimes.
- Moves apply only to values with a resource handle, a future or a `drop` method: see [Ownership of resource handles](#ownership-of-resource-handles).
- Scope-exit cleanup:
  - locals are cleaned up in reverse lexical order at every scope exit, including early exits (`return`, `break`, `continue`, and the error return of `?`)
  - the fields of a struct, the elements of a tuple and the elements of a `Vec` are cleaned up in order, first to last, after the value's own `drop` method ran
  - the value in a `Box` is cleaned up in the place of the box, before the next field. The order is the same for a list with three cells and for one with a million
  - what the body of a `drop` method releases is gone before the body goes on
  - a handle that moved is closed by its new owner and not in the scope it leaves; one that moved on some paths only is closed on the others
- Language-level `Drop` methods:
  - declare the trait in your module, `trait Drop[T] { fn drop(self: T) -> () ...; }`, and implement it: `impl Drop[MyType] { fn drop(self: MyType) -> () { ... } }`
  - for a generic struct, `impl[T] Drop[Lease[T]] { fn drop(self: Lease[T]) -> () { ... } }` gives all instances a `drop`. It cannot ask for more than the struct does: `impl[T: Show] Drop[Lease[T]]` is `E1353`, except when the struct has the bound too (`struct Lease[T: Show]`). Otherwise some values would end without a `drop`, and nothing would say so
  - `impl Drop[Lease[Int]]` is for this instance alone. **All other leases end without a `drop`**, also in a generic function that takes a `Lease[T]`
  - an `impl[T] Drop[T]` for all types is `E1353`
  - `drop` in the trait ends with `;`. A default body is `E1342`, because each type needs its own end. A trait `Drop` with another form of the method, or without it, is `E1342` too. Other traits can have default bodies, and a value with one owner that such a body takes is dropped as in every other function
  - a value of the type has one owner: `drop` runs once, when that owner goes away, wherever the value lives (a local, field, container, closure or async frame). A value that moved runs `drop` in the scope of its new owner, and one that moved on some paths only runs it at the end of its scope on the others
  - after `drop` returns, the memory of the value is freed and the handles in the fields of `self` are closed, unless `drop` closed them
  - the value itself needs no heap storage: creating and dropping a `struct Lease { id: Int }` allocates nothing
  - a value that crosses to another thread is one value with the one that stays: `drop` runs once for both, when the last one goes away
  - a `Drop` impl for a handle type itself (`impl Drop[Map[String, Int]]`) works the same way: `drop` runs for the owner, and the handle is closed after it when it is still open. `Async` and `Set` cannot have one
  - every other type is `E1375`: a primitive type, `String`, `Vec`, `Option`, `Result`, a tuple, `Fn`, a `dyn` type, and the structs of `std`. Put the value into a struct of your program, `struct Owner { value: .. }`, and implement `Drop` for the struct. An alias of your struct is fine
  - only the owner runs `drop`: a call in the program is `E1374`, see [Calling `drop`](#calling-drop)
  - a `drop` method can have effects. The function that lets the value go needs them (`E2001`), see [Effects of `drop` methods](./effects.md#effects-of-drop-methods)
- Resource handle pattern:

```liyana
import std.fs;

fn open_for_append(path: String) -> Result[FileHandle, FsError] effects { fs } capabilities { fs } {
    let file = open_append(path)?;
    Ok(file) // moved out: the returned handle stays open
}

fn append_once(path: String, text: String) -> Result[Int, FsError] effects { fs } capabilities { fs } {
    let file = open_append(path)?; // closed on every exit below
    file_write_str(file, text)?;   // statement call: `file` stays owned here
    read_text("")?;                // an early return still closes `file`
    Ok(1)
}
```

- `Drop` runs for the owner. `liyana run` prints `replaced`, `drop first`, `end of scope`, then `drop second`:

```liyana
import std.io;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Job { name: String }

impl Drop[Job] {
    fn drop(self: Job) -> () effects { io } capabilities { io } {
        println_str(f"drop {self.name}");
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let mut current = Some(Job { name: "first" });
    if true {
        let taken = current; // moves the first job out of `current`
        current = Some(Job { name: "second" });
        println_str("replaced"); // `taken` still has the first job
    };
    println_str("end of scope");
    0
}
```

- `Drop` order. `liyana run` prints `end of scope`, then `drop second`, then `drop first`:

```liyana
import std.io;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Noisy { name: String }

impl Drop[Noisy] {
    fn drop(self: Noisy) -> () effects { io } capabilities { io } {
        println_str(f"drop {self.name}");
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let first = Noisy { name: "first" };
    let second = Noisy { name: "second" };
    println_str("end of scope");
    0
}
```

- A panic runs the `drop` methods too, see [Panics](#panics).

## Calling `drop`

Only the owner of a value runs its `drop` method. A call in the program would run it a second time, so it is `E1374` in every form: `x.drop()`, `Lease::drop(x)`, on a field, an element or `self`, on a `dyn` value, on a type parameter with a `Drop` bound, and `Lease::drop` as a function value. A method named `drop` that belongs to another trait or to an inherent `impl` is an ordinary method. The end of a value does not run it, so `fn drop(self) -> ()` in an inherent `impl` gets the warning `E1342`.

- To end a value earlier, put its local into a block of its own: `{ let x = ..; .. }`. `let _ = x;` does not end it (see [Discarded values](#discarded-values)).
- To do the work at a chosen point, write a method with another name that `drop` can also call. The owner still runs `drop` later, so record that the work is done. `liyana run` prints `finish first`, `end of main`, then `finish second`:

```liyana
import std.io;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Report { name: String, open: Bool }

impl Report {
    fn finish(self: Report) -> () effects { io } capabilities { io } {
        println_str(f"finish {self.name}");
    }

    fn close(&mut self) -> () effects { io } capabilities { io } {
        if self.open {
            self.finish();
            self.open = false;
        };
    }
}

impl Drop[Report] {
    fn drop(self: Report) -> () effects { io } capabilities { io } {
        if self.open {
            self.finish();
        };
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let mut first = Report { name: "first", open: true };
    let second = Report { name: "second", open: true };
    first.close(); // `drop` finds `open` false and does nothing
    println_str("end of main");
    0
}
```

## Discarded values

`let _ = expr;` binds no name, so its value has no scope to wait for. It is a temporary and is cleaned up at the end of the statement. An expression statement (`f();`, which [must not ignore a `Result`](./statements.md#ignored-results)) and the parts that `_` skips in a destructuring `let` (`let (a, _) = f();`) follow the same rules. `let _` keeps nothing, so it moves nothing:

| Statement | Cleanup |
|---|---|
| `let _ = f();` | the result is cleaned up at the end of the statement |
| `let _ = x;`, `let _ = x.field;`, `let _ = &x;` | nothing: `x` is not moved, stays usable, and is cleaned up at the end of its own scope |
| `let _ = take(x);` | `x` moves when `take` takes it over, as in every other call; the result is cleaned up at the end of the statement |
| `let _ = pass(x);`, `let _ = map.insert(m, k, v);` | nothing, when the result is the argument itself: the local keeps it |
| `let _ = Holder { m: m };`, `let _ = Some(open());` | the new value is cleaned up at the end of the statement with everything in it, so `m` moves into it |
| `let _ = if c { x } else { f() };` | decided by the branch that ran: `x` stays with its scope, the result of `f()` is cleaned up. `match` and blocks work the same way. `break x` moves `x` out of the loop, so the value is cleaned up at the end of the statement |

- Every value in the table is cleaned up once. `?` and `return` inside `expr` leave as usual: the locals in scope are cleaned up and nothing is discarded.
- `for _ in items` cleans up an item with a resource handle or a `drop` method before the body runs (see [Iterators](./iterators.md)).
- The result of a call through a closure or `dyn` value (`let _ = make_one();` with `let make_one = || -> Noisy { ... };`) belongs to the caller and is cleaned up at the end of the statement.

`liyana run` prints `drop temporary`, `still named`, then `drop named`:

```liyana
import std.io;

trait Drop[T] {
    fn drop(self: T) -> () effects { io } capabilities { io };
}

struct Noisy { name: String }

impl Drop[Noisy] {
    fn drop(self: Noisy) -> () effects { io } capabilities { io } {
        println_str(f"drop {self.name}");
    }
}

fn main() -> Int effects { io } capabilities { io } {
    let named = Noisy { name: "named" };
    let _ = Noisy { name: "temporary" };
    let _ = named;
    println_str(f"still {named.name}");
    0
}
```

## Debug Leak Detection

- `liyana run --check-leaks <input>` runs the program with a checking runtime. It tracks every heap block and reports:
  - **leaks**: blocks that are still live when the program ends
  - **open handles**: resources of the types listed in [What is freed, and when](#what-is-freed-and-when) that nothing closed. A map without entries holds no block, so only this report shows it. Channels and locks in a [cycle](#what-is-freed-and-when) are in this report too. A task that nobody joined gets up to 5 seconds to end; one that still runs then is reported as `Task`, with everything that it uses. An async operation of `std.net` or `std.tls` that still runs is reported as `AsyncOp`
  - **memory errors**: a block that is released twice, used after it was freed, or written after it was freed. A correct compiler and runtime cause none, so report one as a bug, unless your own C code caused it
- Normal mode (`liyana run` without `--check-leaks`) keeps tracking disabled.
- On clean runs, exit behavior is unchanged. A program that calls `exit` is not checked for leaks. One that panics is checked, except when `main` panics while tasks still run.
- `make examples-leak-check` (part of `make ci`) runs every example this way.
- On detected leaks, runtime exits non-zero and emits a structured stderr record:

```json
{"code":"memory_leak_detected","count":1,"bytes":48,"first_allocation":{"site":"generated-llvm","line":0}}
```

- `count`: number of live allocations at process exit.
- `bytes`: sum of leaked byte sizes.
- `first_allocation`: first live allocation site by allocation order.
- Site precision:
  - Runtime C allocations report `site`/`line` from runtime source locations.
  - LLVM-generated heap allocations (for example closure-capture heap env allocations) report `site` as `generated-llvm` with `line: 0` by design.

- Open handles have their own record, with the number for each type, and the same non-zero exit:

```json
{"code":"open_handle_detected","count":2,"handles":{"Arc":1,"Map":1}}
```

- A memory error stops the program at once with a non-zero exit and a record with `"code":"memory_error_detected"`. Its `kind` is `double_free`, `use_after_free`, `write_after_free`, `unknown_pointer` or `not_shared` (a lock got a value with storage that only its thread may count).
- The values of thread-locals in the main thread are released before the check and are not reported as leaks.
- More output, on stderr, for `--check-leaks` runs:
  - `LIYANA_LEAK_TRACE=1` lists every live block with its allocation site and size.
  - `LIYANA_LEAK_STATS=1` prints the number of allocations and the largest amount of live heap memory. A loop that runs in constant memory has the same `peak_bytes` for any number of turns:

```json
{"code":"memory_usage","allocations":1828005,"peak_bytes":3426}
```

- ASan path:
  - `liyana run --asan <input>` or `LIYANA_RUN_ASAN=1 liyana run <input>`
  - `LIYANA_ASAN=1` for direct build/codegen compile paths.
  - AddressSanitizer checks each read and write of the program and of the runtime. It finds a plain read of a released block, which `--check-leaks` cannot see.
- Counts of the work, not of errors: `liyana run --count-memory <input>` writes how many blocks and bytes the program asks for, how much it copies and how often it counts a reference, see [Counts of Memory Operations](memory-counts.md).
- ThreadSanitizer path:
  - `liyana run --tsan <input>`, and `LIYANA_TSAN=1` for direct build/codegen compile paths. Not together with `--asan`.
  - It reports two threads that use the same memory at the same time without a lock. Liyana code alone cannot do that, so a report is a bug in the compiler, the runtime or your own C code.

## Vec Capacity APIs

`std.vec` has functions for the capacity of a vector:

- `new_vec_with_capacity[T](capacity: Int) -> Vec[T]`
- `reserve[T](v: Vec[T], additional: Int) -> Vec[T]`
- `try_reserve[T](v: Vec[T], additional: Int) -> Result[Vec[T], ReserveError]`
- `shrink_to_fit[T](v: Vec[T]) -> Vec[T]`

Runtime behavior contract:

- `new_vec_with_capacity` pre-allocates backing storage up to `capacity`.
- `reserve` ensures capacity for `len(v) + additional` without changing length.
- `try_reserve` does the same as `reserve`, and returns an error when that cannot work (see [Running out of memory](#running-out-of-memory)).
- `shrink_to_fit` reduces capacity to current length (`cap == len`), preserving values.
- Growth factor remains 2x when capacity must grow.
- A removal can reduce the capacity of a large vector (see [Value semantics of collections](#value-semantics-of-collections)).

To find the loops where `reserve` helps, use `liyana check --report-ownership=full`. It names each loop that fills a list, with the number of elements and the statement for the place before the loop, or [the reason why there is none](../agent-tooling/ownership-report.md#lists-that-a-loop-fills).

AI-friendly pattern:

```liyana
import std.vec;

fn demo() -> Int {
    let mut v: Vec[Int] = vec.new_vec_with_capacity(8);
    v = vec.reserve(v, 16);   // plan upcoming pushes
    v = vec.push(v, 1);
    v = vec.push(v, 2);
    v = vec.shrink_to_fit(v); // cap now equals len
    vec.vec_cap(v)
}
```

## Panics

A panic is an error that the code does not expect: an index outside of a vector, an integer overflow, a failed contract, `panic(msg)`. It writes its message and place to standard error. Then it leaves one function after the other, and each of them releases what it owns, the newest value first:

```liyana
import std.concurrent;
import std.io;
import std.vec;

trait Drop[T] { fn drop(self: T) -> () effects { io } capabilities { io }; }
struct Door { id: Int }
impl Drop[Door] {
    fn drop(self: Door) -> () effects { io } capabilities { io } { println_str(f"close {self.id}"); }
}

fn read(door: Door, index: Int) -> Int {
    let values = [1];
    door.id * values[index]
}

fn main() -> Int effects { concurrency, io } capabilities { concurrency, io } {
    let result = match try_spawn(|| -> Int {
        let first = Door { id: 1 };
        let second = Door { id: 2 };
        first.id + read(second, 7)
    }) {
        Ok(task) => join_value(task),
        Err(e) => Err(e),
    };
    match result {
        Ok(_) => 1,
        Err(Panic) => { println_str("the task failed"); 0 },
        Err(_) => 1,
    }
}
```

It prints `close 2`, `close 1` and `the task failed`. `read` only borrowed the second door, so its owner closes it, once.

- **Where it ends.** A panic in a task ends this task. `join_value` returns `Err(Panic)`, and so does `scope_join_all` for a scope with such a task. The other tasks go on. `try_scoped` returns the result of its closure, also when a task of the scope ended with a panic, so call `scope_join_all` in the closure to see it. A panic in `main` ends the program with exit code 1, after the `drop` methods.
- **What it releases:** locals, temporaries, arguments that were ready for a call, the captured values of closures, the frames of `async` functions, and guards of locks.
- **A change through a `RefMut`** or in a `&mut self` method that came before the panic stays. The owner of the place releases the new value.
- **An invariant can be false.** The check of an `invariant` comes after the change, and it panics. A `drop` method can see the struct with the false invariant then, and so can the code that opens a lock again with `clear_panic`.
- **A place that waits for its new value is empty.** `self.part = next(self.part)` hands the old value to the call, and so does `v[i] = next(v[i])`. When `next` panics, there is no value to put back. A `drop` method can read the place then, and so can the code that opens a lock again with `clear_panic`. A number is 0, a `String`, `Vec`, `Map` or `Set` is empty, and an enum is its first variant with such values. An enum of two variants, one without a value and one that is or has a `Box`, a closure or a `dyn` value, is the variant without a value, also when that variant is not the first one: `Leaf` for `enum Tree { Node(Int, Box[Tree]), Leaf }`. A part with a [refinement type](./types.md#refinement-types) or a newtype with a condition keeps its value, because the condition is true for each value of the type. An enum is then its first variant without such a part, and when each variant has one, it stays the same variant. The read of a `Box`, the call of a closure and the call of a `dyn` method are a panic, and so is `Some(self.part)` with one of them: `empty_place: an earlier panic left this place without a value`. Give the place a new value to go on.
- **A panic in a `drop` method** does not keep the other values of the function, or the other parts of the same value, from their end.
- **Two panics at the same time** end the program with exit code 1: a `drop` method that panics while another panic runs it. The message is ``a `drop` method panicked during another panic``. Do nothing in a `drop` method that can panic.
- **What a run without a panic pays.** The cleanup is in blocks of its own, which only a panic enters. The program file gets larger by them.
- **Not a panic:** [no memory](#running-out-of-memory), [no stack](#running-out-of-stack) and `exit`. No `drop` method runs then.
- **Where it does not work.** On Windows and WebAssembly (`wasm32`), and in a function of an `obj` or `lib` artifact that C code calls, a panic writes its message and ends the program at once. No `drop` method runs.

Runnable example: [`examples/core/drop_on_panic.liy`](../../examples/core/drop_on_panic.liy).

### Going on after a panic

`panic.catch` from `std.panic` runs a closure and returns `Ok(result)`, or `Err(info)` when the closure panics. Use it around a piece of work that must not end the rest, such as one order of many. For an error that the caller should handle, use `Result`.

```liyana
import std.io;
import std.panic;

fn share(total: Int, people: Int) -> Int { total / people }

fn main() -> Int effects { io } capabilities { io } {
    match panic.catch(|| share(100, 0)) {
        Ok(value) => println_int(value),
        Err(info) => println_str(f"failed: {info.message}"),
    };
    println_str("next order");
    0
}
```

It prints `failed: division_by_zero{op:div,type:Int}: integer division by zero` and `next order`.

- **What `info` has.** `message`, and the `line` and `column` in the file with `main`. Both are 0 when the place is not known: the panic comes from another file, or from inside of `std`. Run the program with `LIYANA_BACKTRACE=1` to see the functions then. The message is never empty, and it also goes to standard error, as for every panic.
- **What is released:** everything that the closure owns, as in a task. A captured value with one owner, such as a file, moves into the closure and ends with it, as for every closure.
- **The closure cannot change a value outside of itself.** A panic can stop it between two changes, and then the program would go on with a value that is half changed. So it cannot capture a `RefMut` (`E1340`) or change a captured variable (`E1341`). Return the new value, and assign it in the `Ok` case. A captured `Ref` is allowed, so a closure that only reads the value behind a `RefMut` `r` can capture `let value = &*r;`.
- **Effects.** `catch` has the effects of the closure without `panic`, because no panic leaves it. So a function that catches its own `panic(..)` does not declare it ([Effect variables](./effects.md#effect-variables)).
- **Inside of each other.** The closest `catch` or task gets the panic. A `drop` method that runs because of a panic can use `catch` itself.
- **What it does not catch:** two panics at the same time, [no memory](#running-out-of-memory), [no stack](#running-out-of-stack) and `exit`. On Windows and WebAssembly (`wasm32`) it catches nothing, because every panic ends the program there.

**A lock that a panic opened is marked.** When a panic ends the guard of a `Mutex` or `RwLock`, the lock gets its value back as it was at that moment, so it can be half changed. From then on `lock`, `read_lock` and `write_lock` return `Err(Panic)`. `clear_panic(m)` and `clear_rwlock_panic(rw)` remove the mark. The lock then gives out that value again: check it, or put a new one in its place. A guard that a `drop` method takes and gives back during a panic leaves no mark, because that code runs to its end.

**A server goes on after a request that panics.** Run the work for each request in `panic.catch`. After a panic, send the client an answer that says so and end its connection, because nobody knows how much of an answer went out before. The rules above hold for such a handler too: it captures no `RefMut` (`E1340`), and a lock that it held is marked. A server without `panic.catch` that has a task for each connection loses only the connection. The [cookbook](../io-cookbook.md#10-a-server-that-goes-on-after-a-panic) has a complete server.

Runnable examples: [`examples/core/catch_panic.liy`](../../examples/core/catch_panic.liy), and [`examples/core/catch_many_panics.liy`](../../examples/core/catch_many_panics.liy) with 10,000 panics that leave no memory behind. [`empty_place_after_panic.liy`](../../examples/core/empty_place_after_panic.liy) gives a lock a new value after a panic took the old one. [`catch_panic_invalid.liy`](../../examples/core/catch_panic_invalid.liy) and [`catch_panic_reference_invalid.liy`](../../examples/core/catch_panic_reference_invalid.liy) show the errors.

## Where memory comes from

Texts, lists, boxes, closures and all other values with storage have a block of memory. A block of up to 496 bytes comes from the runtime, because the allocator of the system needs more time for a small block than most programs need to use it. Larger blocks come from the system.

- A thread gets its small blocks from pages of its own, so threads do not wait for each other. A value that ends on another thread gives its block back to the thread that made it.
- Pages without a block go to the next thread that needs one, and after a moment back to the system.
- A program can use up to 64 GB in small blocks. After that, small blocks come from the system too. This is also so when the system does not give the program a range of 66 GB of addresses, for example under `ulimit -v`. The range needs no memory before the program uses it, but tools show it as virtual memory.
- The first 128 small blocks of each thread come from the system, so a task that only waits needs no pages.

**`--system-allocator`.** `liyana build --system-allocator` and `liyana run --system-allocator` take every block from the system. The program does the same. Use it for a tool that looks at each block, such as `leaks` and `heap` on macOS or Valgrind on Linux, and to replace the allocator of the system, for example with `LD_PRELOAD`. A build with `--check-leaks`, `--asan` or `--tsan`, and one for WebAssembly, always takes all blocks from the system.

**What a short text costs.** A `String` has one form for every length. There is no special form for short texts.

- The value has 24 bytes: where the bytes are, how many there are, and how much room there is. The bytes are in a block of their own, which has 17 bytes more than the text and a multiple of 16 in all. So a text of 7 bytes needs 32 bytes, and one of 23 or 24 bytes needs 48.
- Text in the source is static data and needs no block. This is also so for `""`.
- An assignment, a parameter, a field, an element of a list and an entry of a map hold the value. They ask for no block for the text and copy no bytes, whatever its length is. A list or a map asks for one when it grows.
- An operation that makes a new text asks for one block for it. A number or a `Bool` in an f-string asks for none: `f"{a} of {b}"` has one block, for the text. A `Char`, and a value whose type has its own `display`, ask for one more, which goes back when the text is complete.

You can rely on the third point, because it is what a [value](#ownership-of-data) is. The sizes and the number of blocks for an operation are how it is today, and a later version can need less. `liyana run --count-memory` counts them for [each place](memory-counts.md). [The measurements](../prod-readiness/ownership-optimizations.md#16-short-texts-inside-of-the-value) say why there is no form for short texts.

## Running out of memory

An allocation never fails silently. When there is no memory for a value, the program ends at once with exit code **71** and a message that names the size:

```text
Liyana runtime: out of memory: cannot allocate 40000000000000000 bytes
```

- The program itself has this exit code. `liyana run` returns 1 for every program that fails.
- This is not a panic. No `drop` method runs and no handle is closed, because that could need memory too. Nothing in the program can catch it. Text that the program printed before is not lost.
- A size that no memory can have ends the program in the same way, such as `vec.reserve(v, 9223372036854775807)`.
- Input that is too large for a limit of the library stays an error that the program gets, for example a JSON text that is nested too deeply.

**A size from outside.** Do not trust a length that comes from a file or from the network. `vec.try_reserve` asks for the room and returns an error instead of ending the program:

- `TooLarge`: no vector can have so many elements. A vector has at most 2^40 - 1.
- `OutOfMemory`: there is not enough memory now.

```liyana
import std.vec;

fn read_items(claimed: Int) -> Result[Vec[Int], ReserveError] {
    let empty: Vec[Int] = [];
    let mut items = vec.try_reserve(empty, claimed)?;
    for i in 0..claimed {
        items = vec.push(items, i * i);
    };
    Ok(items)
}
```

A copy of the vector that the program keeps is not changed by an error. [`examples/core/try_reserve.liy`](../../examples/core/try_reserve.liy) shows this.

`try_reserve` tells you what the system says. Linux and macOS promise more memory than they have, and stop a process later when it uses too much. So also set a limit of your own for sizes from outside.

**For tests.** In a `--check-leaks` run, `LIYANA_TEST_FAIL_ALLOCATION=n` makes the n-th allocation of the program fail.

## Running out of stack

Each nested call needs room on the stack of its thread. A recursion that is too deep ends the program with exit code **70** and a message:

```text
Liyana runtime: stack overflow: the program has too many nested calls
```

As above, no `drop` method runs, nothing in the program can catch it, and `liyana run` returns 1.

| Thread | Stack |
|---|---|
| Main thread on macOS | 64 MiB. It is a part of the program file |
| Main thread on Linux | 64 MiB, or more with `ulimit -s`. Less when the system does not allow it (`ulimit -Hs`) |
| Task (`try_spawn`, `try_scope_spawn`, ...) | 8 MiB |
| Task of `try_spawn_with_stack` | The size that the program gives |

A small function needs about 30 to 50 bytes for each call, so the main thread has room for more than 1,000,000 nested calls and a task for more than 100,000. A function with many locals needs more, above all in a debug build. A [tail call](#tail-calls) needs none. For data that can be nested without a limit, use a loop with a `Vec` as the list of open work.

**A larger stack.** `concurrent.try_spawn_with_stack(stack_bytes, f)` starts a task that has the room for a deeper recursion:

```liyana
import std.concurrent;
import std.io;

fn depth(n: Int) -> Int { if n == 0 { 0 } else { 1 + depth(n - 1) } }

fn main() -> Int effects { io, concurrency } capabilities { io, concurrency } {
    match concurrent.try_spawn_with_stack(256 * 1024 * 1024, || -> Int { depth(200000) }) {
        Ok(task) => print_int(concurrent.join(task).unwrap_or(0)),
        Err(_) => println_str("no thread with this stack"),
    };
    0
}
```

- The size goes up to the next multiple of 64 KiB, and the smallest stack has 256 KiB.
- A size of zero or less is `Err(InvalidInput)`. A size that the system refuses is `Err(Io)`, as when no other thread can start. What the closure captured is dropped then.
- The system takes memory only for the part of the stack that the task uses. The stack goes away with the task, and no other task gets its thread.
- Everything else is as for `try_spawn`: the result, a panic, a cancellation, and the message above with exit code 70 when this stack is too small, too.
- On Windows and WebAssembly (`wasm32`) every size above zero is `Err(Io)`. A program for WebAssembly has one stack, and the build fixes its size.

[`examples/core/deep_recursion.liy`](../../examples/core/deep_recursion.liy) walks through a tree with 200,000 levels.

The message exists on Linux and macOS, on x86-64 and arm64. On Windows it is not tested. In other places, and for C code that uses the stack of a thread of its own, the system ends the program with a signal. In a run with `--asan` or `--tsan`, the sanitizer reports the overflow.

## Limits that stay

These limits belong to the model. No later version is planned to remove them.

| Limit | What to do |
|---|---|
| A channel or lock that holds a copy of itself is never closed. | Break the cycle by hand, see *Cycles* in [What is freed, and when](#what-is-freed-and-when). `--check-leaks` shows it. |
| The program does not wait for its tasks. When `main` returns, a task that still runs ends in the middle of its work, and no `drop` runs for it. | Join every task whose work matters. |
| Without memory or stack the program ends at once: no `drop` runs, no handle closes, and nothing in the program can catch it. Texts that wait for an open file are still written ([when](../io-filesystem.md#when-a-write-reaches-the-file)). | Set limits for sizes from outside and use `vec.try_reserve`, see [Running out of memory](#running-out-of-memory). For data that can be nested without a limit, use a loop or a task with a larger stack, see [Running out of stack](#running-out-of-stack). |
| `exit` ends the program without cleanup, and the leak check does not run. | Return from `main` instead. |
| On Windows and WebAssembly (`wasm32`) a panic ends the program: no `drop` runs, no handle closes, and `panic.catch` does not catch it. A better way is not planned at the moment (2026-12-24). | Use functions that return an `Option` or a `Result`, such as `vec.get` and `checked_add`. Run a server on Linux or macOS. |
| A key of a `Map` and a member of a `Set` cannot have one owner (`E1362`). | Use a number or a text that names the value as the key. |
| Nothing takes a value with one owner out of a `Map`. | Change it in its place, or use a `Vec`, which has `vec.take_at`. |
| A `for` loop over a `Vec` of values with one owner takes the vector. | Use an index to keep it: `for i in 0..vec.vec_len(maps) { map.size(maps[i]); }`. |
| A value with a `drop` method keeps its parts, and so do a closure and an `Arc` (`E1327`). | Use the part in place, or build a second one. Give a value to a task as an argument, with `try_spawn_with`. |
| A panic and `exit` call no method of `#[must_end(..)]`. | Put a part with a `drop` method or a handle into the value, see [Values that must be ended](#values-that-must-be-ended). |
| `Drop` works for a struct or enum of your program, generic or not, and for a handle type such as `Map[String, Int]`. For `String`, `Vec`, a tuple and other types it is `E1375`. | Put the value into a struct. |
| The signature does not show whether a function takes a parameter, so a change of the body can break its callers. | Look at the mode, see [How to see the mode of a parameter](#how-to-see-the-mode-of-a-parameter). `liyana diff --semantic` finds such a change between two versions. |
| A copy that nobody meant is no error. It costs time and memory when the value changes later. | `liyana check --report-shares`, and [`#[no_share]`](#no_share) where a copy would be too slow. |
| A closure or `dyn` value stays until the end of its scope, also after its last use. | Put it into a block of its own. |
| A program cannot use a socket, file or process that it inherits from the process that started it: no function makes a handle out of a number. | Open the resource in the program, for example connect to an address that the other process passes on. |
| The compiler does not see what C code does. | A function called through `extern "C"` must not free its arguments or keep them. `--asan` finds many mistakes. |
| Freed memory goes back to [an allocator](#where-memory-comes-from), which can keep some of it. The process can then look larger than its values. | Compare `peak_bytes` of a run with `LIYANA_LEAK_STATS=1`, and not the size of the process. |

## Tail Calls

- Tail-position recursive returns are optimized automatically when caller/callee signatures match. The locals of the caller are cleaned up before the call. A function that owns a resource handle and passes a value that may use it keeps its frame until the call returns.
- Supported forms include self recursion and mutual recursion. The right side of a final `&&` or `||` is in tail position too: `at == list.len() || list[at] > 0 && all_positive(list, at + 1)`.
- Non-tail recursion semantics are unchanged.
- Detailed guidance and runnable example:
  - [`docs/runtime-performance/tail-call-optimization.md`](../runtime-performance/tail-call-optimization.md)
  - `examples/core/tail_call_optimization.liy`

## Diagnostic mapping

- `E1263`: mutable borrow of a place while a reference to it is still used
- `E1264`: borrow or read of a place while a `RefMut` to it is still used
- `E1265`: assignment to a place while a reference to it is still used, or a `match` guard that changes a matched value with one owner
- `E1266`: assignment to immutable binding
- `E1267`: mutable borrow of an immutable binding, or through a `Ref`
- `E1268`: borrow target is not a local binding, a field path of one or an element of a `Vec` in one
- `E1269`: assignment type mismatch
- `E1277`: use of a value with a resource handle or a `drop` method after it, or a part of it, moved
- `E1278`: move of a value with a resource handle or a `drop` method while a reference to it is still used
- `E1298`: assignment through a `Ref`
- `E1327`: move of such a value out of something that keeps it, or from behind a reference without a new value in the same statement; change of such a value through a name, while something else keeps it
- `E1332`: a reference that gets away from its place: stored, returned, captured by a closure that something keeps, held across `await`, or given to another thread
- `E1333`: an argument that overlaps with a `RefMut` argument of the same call
- `E1334`: a place that ends while a reference to it is still used
- `E1335`: `&mut` of a part of a struct with an `invariant`
- `E1340`: a closure with a captured `RefMut` runs in `panic.catch`
- `E1341`: the closure for `panic.catch` changes a captured variable
- `E1342`: `drop` of a trait `Drop` has a default body or another form than `fn drop(self: T) -> ();`; as a warning, `drop` is in an `impl` without the trait
- `E1353`: a `Drop` implementation for all types, or with a bound that the struct does not have
- `E1357`: a method of `Eq`, `Ord`, `Hash`, `Display`, `Debug` or `Clone` takes such a value over
- `E1362`: a key of a `Map` or a member of a `Set` is such a value
- `E1328`: a generic function that copies its argument is called with such a value
- `E1372`: a function marked `#[no_share]` needs a second owner of a value
- `E1373`: `#[no_share]` on something that is not a function with a body
- `E1382`: a function marked `#[no_alloc]` can ask for heap memory
- `E1383`: a function marked `#[no_copy]` can copy the contents of a value
- `E1384`: a value can get or lose an owner in a function marked `#[no_rc]`
- `E1385`: the compiler cannot prove a promise such as `#[no_alloc]`
- `E1386`: a promise such as `#[no_alloc]` in a wrong place, with arguments, or there twice
- `E1387`: `#[allocation_limit(N)]` in a wrong place, without a number from 0 on, or there twice
- `E1388`: a test requested more memory than its `#[allocation_limit(N)]`
- `E1389`: nobody knows how much memory a test with a limit requested
- `E1374`: a call of the `drop` method of a `Drop` implementation
- `E1375`: a `Drop` implementation for a type that cannot have one
- `E1378`: a function changes a `Map` or `Set` of its caller, and its signature does not say so
- `E2102`: a literal of a handle type of `std`, or a use of a field that belongs to `std`
- `E2025`: a value of a type with `#[must_end(..)]` is lost before a method of the list ended it
- `E2026`: such a value goes to a place where nobody can check its end
- `E2027`: `#[must_end(..)]` at a wrong place, with a name that is no method that ends a value, or on a type with a `drop` method
