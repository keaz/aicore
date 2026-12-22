# Memory and Mutability Reference

See also: [Statements](./statements.md), [Expressions](./expressions.md), [Types](./types.md)

This page documents what the compiler does with memory today, and the mutability and borrow rules that the type checker (`src/typecheck.rs`) enforces. Code generation (`src/codegen/`) emits the cleanup calls described here.

The chosen memory model is **hybrid reference counting** ([ADR 0001: Memory model](../adr/0001-memory-model.md)): shared values are copied in O(1) by sharing storage, changed copy-on-write, and freed when their last copy is gone. That model is the target of the Wave 3 roadmap items. It is not implemented yet. The next section says what holds today.

## What is freed today

**Heap data is not freed.** Memory allocated for `String` and `Bytes` values, `Vec` buffers, closure environments, and the heap parts of structs and enums is never released while the program runs. It is returned to the operating system only when the process exits. A long-running program that keeps building strings or vectors uses more memory over time. `aic run --check-leaks` reports these allocations (see [Debug Leak Detection](#debug-leak-detection)). Freeing them is MEM-T2 ([#470](https://github.com/keaz/aicore/issues/470), Wave 3 item 3.1 in the [execution plan](../prod-readiness/execution-plan.md)).

What is released today:

- **Resource handles** are closed when the local that owns them goes out of scope, on every exit path (end of block, `return`, `break`, `continue`, and the early return of `?`). Closing releases the runtime object (for example the map storage). The types and their close calls:
  - `FileHandle`: `aic_rt_fs_file_close`
  - `Map[K, V]`: `aic_rt_map_close`
  - `Set[T]`: the inner map, through `aic_rt_map_close`
  - `TcpReader`: `aic_rt_net_tcp_close`
  - `TlsStream`: `aic_rt_tls_close`
  - `ByteBuffer`: `aic_rt_buffer_close`
  - `IntChannel`: `aic_rt_conc_close_channel`
  - `IntMutex`: `aic_rt_conc_mutex_close`
  - `IntRwLock`: `aic_rt_conc_rwlock_close`
  - `Arc[T]`: `aic_rt_conc_arc_release`
- **User `Drop` methods** run at the same points, for locals whose type has an `impl Drop[T]` (see below).
- **Async frames**: the frame of an `Async[T]` value is freed when the local that holds it goes out of scope.
- **Stack slots** of locals end at scope exit (`llvm.lifetime.end`). This affects stack space only, not heap data.

A panic stops the process at once: no `Drop` method runs and no handle is closed (drop on panic is MEM-T6, [#474](https://github.com/keaz/aicore/issues/474)).

## Grammar

```ebnf
let_stmt        = "let" "mut"? ident (":" type)? "=" expr ";"
                | "let" "_" (":" type)? "=" expr ";" ;
borrow_expr     = "&" "mut"? unary_expr ;
```

Assignment to places (`p.x = 1`, `v[i] += 1`) is described in [Statements](./statements.md).

## Value semantics of collections

- `Vec[T]` is a value. Every `std.vec` operation that "changes" a vector (`push`, `pop`, `set`, `insert`, `remove_at`, `reverse`, `append`, `clear`, `reserve`, `shrink_to_fit`, `sort`, ...) returns a new `Vec` and leaves its argument, and every other `Vec` value derived from the same base, unchanged:

```aic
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

- Copying a `Vec` (binding it to another name, passing it to a function, storing it in a struct) is O(1): copies share the underlying buffer, and the runtime never writes buffer slots another value can read.
- Cost model:
  - `push` and `append` on the most recent value of a buffer are amortized O(1) per element. The runtime tracks, per buffer, the largest length any value has claimed (its frontier); a value whose length equals the frontier writes the free slots after it in place. Appending to an older value copies the elements into a new buffer first.
  - `pop`, removing the last element, and removing the first element (`remove_at(v, 0)`, which `for` loops over a `Vec` use) are O(1) views of the same buffer.
  - `set`, `insert` (except at the end), `remove_at` in the middle, and `reverse` copy the vector: O(n). Build new vectors with `push`, `map_vec`, `filter_vec`, or `sort` rather than updating elements one at a time in a loop.
  - `sort` is a stable O(n log n) merge sort that returns a new vector.
- Buffers are never reallocated while another value may refer to them, and they are never freed today (see [What is freed today](#what-is-freed-today)). When MEM-T2 adds freeing, it must remove a buffer from the frontier table before freeing it, and account for O(1) front-removal views that point inside a buffer.
- `Deque[T]` is built from two `Vec[T]` values and has the same value semantics.
- `String` and `Bytes` operations always produce new values.
- Handle types have reference semantics: `Map[K, V]`, `Set[T]`, `ByteBuffer`, file handles, sockets, and channels refer to a runtime object, so every copy of the handle observes changes made through any copy. `Map`/`Set` functions that return a map return the same handle.

## Semantics and Rules

- Bindings are immutable by default.
- Reassignment requires `let mut` at declaration time.
- Borrow expressions create reference wrappers:
  - immutable borrow: `Ref[T]`
  - mutable borrow: `RefMut[T]`
- A borrow target must be a local binding or a field path of one (`&x`, `&p.x`); borrowing a call result or other temporary is `E1268`.
- Borrow conflict checks:
  - cannot take `&mut x` if `x` has any active borrow
  - cannot take `&x` while a mutable borrow of `x` is active
- Mutation safety checks:
  - cannot assign to immutable binding
  - cannot assign to binding while any active borrow of that binding exists
- Direct borrow stored in a local (`let r = &x;`) is tracked as a persistent lexical borrow for that binding scope.
- Temporary borrows in expression position (for example call arguments) are released after expression evaluation.
- Borrow checking is block-structured and conservative across control flow:
  - branch bodies are checked in isolated cloned borrow states
  - loop bodies are checked under loop-local borrow state snapshots
- Assignment remains type-checked in addition to mutability/borrow checks.
- Current model focuses on alias/mutability safety for local bindings; explicit lifetime syntax is not part of the surface language.
- Moves (checked today):
  - `let b = a;` moves a local whose type is a struct, including std structs such as `Vec`, `Map`, `Set` and `FileHandle`. Using `a` afterwards is `E1277`; moving it while a borrow of it is active is `E1278`. `Int`, `Bool`, `String`, tuples and enum values are copied, so `a` stays usable.
  - Passing a local to a function does not move it: the caller can still use it after the call.
  - The full ownership rules of the memory model (moves of resource handles, last-use transfer) are MEM-T3 ([#471](https://github.com/keaz/aicore/issues/471)).
- Scope-exit cleanup of resource handles and `Drop` values:
  - locals are cleaned up in reverse lexical order at every scope exit, including early exits (`return`, `break`, `continue`, and the error return of `?`)
  - a local that is moved out is not cleaned up in the scope it leaves: `let b = a;`, `return a`, a tail `a`, and a local placed in a returned struct or enum (`Ok(file)`, `Holder { m }`)
  - a local whose name appears anywhere in a `let` initializer is treated as moved, for example `let n = take(a);`. Nothing cleans it up afterwards: the callee does not drop or close its parameters. Write the call as `let _ = take(a);` or as an expression statement (`take(a);`) to keep the local owned, so it is cleaned up at the end of its scope.
  - `let _ = expr;` moves no local that `expr` names, except into a new value that it cleans up itself (see [Discarded values](#discarded-values))
- Language-level `Drop` methods:
  - declare the trait in your module, `trait Drop[T] { fn drop(self: T) -> () ...; }`, and implement it: `impl Drop[MyType] { fn drop(self: MyType) -> () { ... } }`
  - a local whose type has a `Drop` impl runs `drop` once at scope exit, in reverse lexical order, unless it was moved out (see above)
  - for a resource handle type, a user `Drop` impl replaces the built-in close
- Resource handle pattern:

```aic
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

- `Drop` example. `aic run` prints `end of scope`, then `drop second`, then `drop first`:

```aic
import std.io;

trait Drop[T] {
    fn drop(self: T) -> () effects { io };
}

struct Noisy { name: String }

impl Drop[Noisy] {
    fn drop(self: Noisy) -> () effects { io } {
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

- Not implemented yet: cleanup of the values listed under [Discarded values](#discarded-values), move tracking through control-flow joins, partial moves out of struct fields with destructor semantics, and cleanup on panic.

## Discarded values

`let _ = expr;` binds no name, so its value has no scope to wait for. It follows rule 3 of [ADR 0001](../adr/0001-memory-model.md): a temporary is cleaned up when it is no longer needed, which is the end of the statement. For a value that needs cleanup (a type with a `Drop` impl, a resource handle or an `Async[T]` future):

| Statement | Cleanup |
|---|---|
| `let _ = f();` | the result is cleaned up at the end of the statement |
| `let _ = x;`, `let _ = x.field;`, `let _ = &x;` | nothing: `x` is not moved, stays usable, and is cleaned up at the end of its own scope |
| `let _ = take(x);` | `x` is not moved (a named `let n = take(x);` treats it as moved); a result that needs cleanup follows the next two rows |
| `let _ = pass(x);`, `let _ = map.insert(m, k, v);` | nothing at the statement when the result may be the local's own value: the argument's type is, or holds, the result's type. The local keeps it |
| `let _ = Holder { m: m };`, `let _ = hold(m);` | the new value is cleaned up at the end of the statement, and `m` counts as moved into it |
| `let _ = if c { x } else { f() };` | decided by the branch that ran: `x` stays with its scope, the result of `f()` is cleaned up. `match`, blocks and `break value` work the same way |

- Every value in the table is cleaned up once. `?` and `return` inside `expr` leave as usual: the locals in scope are cleaned up and nothing is discarded.
- `for _ in items` cleans up each item before the body runs, unless the iterator may still hold it (see [Iterators](./iterators.md)).
- A call through a closure or `dyn` value that is a local (`let _ = make_one();` with `let make_one = || -> Noisy { ... };`) counts as a value the local may hold, because a closure can return a value it captured. Its result is not cleaned up. Bind it to a name to clean it up at the end of the scope.

Values that are not cleaned up today, and that `_` does not change:

- the result of an expression statement (`f();`): write `let _ = f();` to clean it up
- the part of a destructuring `let` that `_` skips (`let (a, _) = pair;`)
- the items of `for x in items`
- values inside a `Vec`, tuple, `Option`, `Result` or plain struct, also when `let _` discards the container. `let _ = f()?;` cleans up the unwrapped value

MEM-T2 ([#470](https://github.com/keaz/aicore/issues/470)) and MEM-T3 ([#471](https://github.com/keaz/aicore/issues/471)) cover these.

`aic run` prints `drop temporary`, `still named`, then `drop named`:

```aic
import std.io;

trait Drop[T] {
    fn drop(self: T) -> () effects { io };
}

struct Noisy { name: String }

impl Drop[Noisy] {
    fn drop(self: Noisy) -> () effects { io } {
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

- Leak tracking is opt-in via `aic run --check-leaks <input>`. Because heap data is not freed yet, most programs that build strings, vectors or closures report leaks; use it to measure allocation counts, not as a pass/fail gate.
- Normal mode (`aic run` without `--check-leaks`) keeps tracking disabled.
- On leak-free runs, exit behavior is unchanged.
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

- ASan path:
  - `aic run --asan <input>` or `AIC_RUN_ASAN=1 aic run <input>`
  - `AIC_ASAN=1` for direct build/codegen compile paths.

## Vec Capacity APIs

`std.vec` now exposes explicit capacity-management APIs:

- `new_vec_with_capacity[T](capacity: Int) -> Vec[T]`
- `reserve[T](v: Vec[T], additional: Int) -> Vec[T]`
- `shrink_to_fit[T](v: Vec[T]) -> Vec[T]`

Runtime behavior contract:

- `new_vec_with_capacity` pre-allocates backing storage up to `capacity`.
- `reserve` ensures capacity for `len(v) + additional` without changing length.
- `shrink_to_fit` reduces capacity to current length (`cap == len`), preserving values.
- Growth factor remains 2x when capacity must grow.

AI-friendly pattern:

```aic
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

## Tail Calls

- Tail-position recursive returns are optimized automatically when caller/callee signatures match.
- Supported forms include self recursion and mutual recursion.
- Non-tail recursion semantics are unchanged.
- Detailed guidance and runnable example:
  - [`docs/runtime-performance/tail-call-optimization.md`](../runtime-performance/tail-call-optimization.md)
  - `examples/core/tail_call_optimization.aic`

## Small String Optimization (Map Runtime Storage)

- Runtime map storage in the C runtime applies small-string optimization (SSO) for map string fields.
- Strings with byte length `<= 23` are stored inline (no per-value heap allocation for stored map entry strings).
- Strings with byte length `>= 24` remain heap-backed.
- API behavior is unchanged; this is a runtime storage optimization.
- Detailed guide and benchmark workflow:
  - [`docs/runtime-performance/small-string-optimization.md`](../runtime-performance/small-string-optimization.md)
  - `examples/core/sso_map_workload.aic`

## Diagnostic mapping

- `E1263`: conflicting mutable borrow
- `E1264`: immutable borrow while mutable borrow is active
- `E1265`: assignment while borrowed
- `E1266`: assignment to immutable binding
- `E1267`: mutable borrow of immutable binding
- `E1268`: borrow target is not a local binding or a field path of one
- `E1269`: assignment type mismatch
- `E1277`: use of a local after `let b = a;` moved its struct value
- `E1278`: move attempted while an overlapping borrow is active
