# Effects Reference

See also: [Expressions](./expressions.md), [Contracts](./contracts.md), [Modules](./modules.md)

This page documents declared effect syntax and enforcement. The Rust compiler implements it: `src/effects.rs` and `src/type_names/effects.rs` (names), `src/typecheck.rs` (rules) and `src/totality.rs` (loop and recursion facts). The frozen self-host checker does not know `panic`, `diverge`, `total` or declared effects.

## Grammar

```ebnf
effects_clause  = "effects" "{" effect_name ("," effect_name)* ","? "}" ;
capabilities_clause = "capabilities" "{" capability_name ("," capability_name)* ","? "}" ;
effect_name     = module_path ;   (* `io`, `db`, or with the module: `storage.db` *)
capability_name = module_path ;
effect_decl     = "effect" ident ";" ;

fn_decl         = "total"? "unsafe"? "fn" ident ... "->" type effects_clause? capabilities_clause? ... block ;
async_fn_decl   = "async" "fn" ident ... "->" type effects_clause? capabilities_clause? ... block ;
extern_fn_decl  = "extern" string "fn" ident "(" params ")" "->" type extern_effects ";" ;
extern_effects  = "effects" "{" ( effect_name ("," effect_name)* ","? )? "}" ;
```

## Semantics and Rules

- Functions are pure by default when no `effects { ... }` clause is present.
- The effects of the language are fixed by `KNOWN_EFFECTS`. A program can add [its own](#declared-effects).
  - `io`, `fs`, `net`, `time`, `rand`, `env`, `proc`, `concurrency`
  - the control effects `panic` and `diverge` (see [Panic and divergence](#panic-and-divergence))
- Frontend normalization canonicalizes effect signatures:
  - unknown effect names are rejected
  - duplicate effect names are rejected
  - accepted effect sets are sorted by name, and equal names by module
- Frontend normalization canonicalizes capability signatures:
  - unknown capability names are rejected
  - duplicate capability names are rejected
  - accepted capability sets are sorted deterministically
- Direct-call rule: callee declared effects must be a subset of caller declared effects.
- Trait rule: a method of an `impl` can have fewer effects than the method of the trait, but not more (`E1108`). Which of the two sets a call needs is in [Default method bodies](./generics.md#default-method-bodies).
- Transitive rule: call-graph closure is analyzed; if caller can reach an effect transitively, that effect must be declared on the caller.
- Capability authority rule: caller must declare matching `capabilities { ... }` for declared and transitive effects. `panic` and `diverge` grant no authority, so they need no capability (`capabilities { panic }` is `E2007`). A method needs the effects, but no `capabilities`: only free functions and the default bodies of trait methods are checked for them.
- Contract purity rule: `requires`, `ensures`, and struct `invariant` expressions are pure contexts; effectful calls inside them are rejected.
- Async does not bypass effect accounting:
  - calling `async fn` still contributes the callee effect set
  - `await` does not erase effect obligations
- Resource protocol checks detect invalid use-after-close/double-close patterns for selected handles:
  - `Sender[T]`: `send`, `try_send`, terminal `close_sender`
  - `Receiver[T]`: `recv`, `try_recv`, `recv_timeout`, terminal `close_receiver`
  - `IntChannel`: `send_int`, `recv_int`, terminal `close_channel`
  - `IntMutex`: `lock_int`, `unlock_int`, terminal `close_mutex`
  - `Task`: terminal `join_task` or `cancel_task`
  - `FileHandle`: `file_read_line`, `file_write_str`, terminal `file_close`
  - TCP/UDP/process handles (`TcpStream`, `UdpSocket`, `ProcHandle`): terminal lifecycle via `tcp_close`, `udp_close`, `wait`, `kill`
  - async net operation handles: terminal wait via `async_wait_int` / `async_wait_string`
- Diagnostics are stable and machine-readable: `E2001`..`E2010` for effect, capability, protocol and `extern` checks, `E2012`..`E2015` for [total functions](#total-functions), and `E2021`..`E2024` for [declared effects](#declared-effects).

## Declared effects

The effects of the language say which part of the system a function touches. A program can declare effects of its own for what matters to it, such as its database, its payments or its audit log (VERIFY-T8, #493):

```aic
import std.io;

/// Reads or changes the rows of the order database.
effect db;

fn count_orders() -> Int effects { db } capabilities { db } { 40 }

// E2001 without `db`: the caller of `report` sees that it reads the database.
fn report() -> Int effects { db } capabilities { db } { count_orders() + 2 }

fn main() -> Int effects { db, io } capabilities { db, io } {
    print_int(report());
    0
}
```

- `effect db;` stands at the top level of a file, with `pub` or `pub(crate)` before it if needed. It has a name and nothing else (`E2021`). `effect` is a word of the language only there, so a function or a variable can have the name `effect`.
- Every rule on this page treats a declared effect like one of the language: `E2001`, `E2005`, contracts (`E2002`), `extern` functions, methods and trait methods. It is allowed in a `total fn`, because it does not say how control leaves a function.
- It needs the capability with its name: `capabilities { db }` (`E2009`).
- A declared effect does not include another one. A function that writes to the database over the network has `effects { db, net }`. The effect `db` alone says that a function touches the database, and `aic check` does not know how.
- The compiler cannot see on its own that a function has a declared effect. It comes from the clauses of the functions that do the work: give them `effects { db }`, and the rules carry it to every caller.
- The names of the language cannot be declared again (`E2022`). Two declarations of one name in a module are `E1100`. Effects have a namespace of their own, so a function or a type can have the name of an effect.

### Effects and modules

An effect belongs to the module that declares it, and its name follows the rules of other items ([Modules](./modules.md)):

- Without a modifier only its module can name it. `pub(crate) effect db;` is for the modules of the package, and `pub effect db;` for all.
- Another module imports the module of the effect and writes the short name, or a path: `effects { db }`, `effects { storage.db }`, `effects { app.storage.db }`. Without the import the name is `E2102`, and the fix adds the import.
- Two modules can declare effects with one name. They are two effects: `billing.db` does not allow a call that needs `storage.db`. When a module sees both, the short name is `E2104`, and a path tells them apart. The own declaration of a module goes before an imported one. `aic` prints an effect with its module when the program has several with that name.
- Whoever can call a function must be able to write its effects. So a function that is more visible than one of its effects is `E2023`: a `pub fn` with a private effect, for example. This counts for free functions, `extern` functions, `pub` methods, and the methods of a `pub` trait. The fix changes the declaration of the effect.
- That holds over packages too. If `app` depends on `a`, and `a` on `b`, a function of `a` can have an effect of `b`. `app` can `import` the module of `b` that declares it, without `b` in its own manifest.
- The fixes for `E2001`, `E2005` and `E2009` write the name that is right in the file, and add the import when it is missing.

```aic error=E2023
effect cache;

pub fn cached_total() -> Int effects { cache } capabilities { cache } { 40 }

fn main() -> Int { 0 }
```

`aic check --warn-unused` reports an effect that no function has (`E2024`). A `///` comment before the declaration is its documentation: `aic doc`, `aic context` and the hover of the language server show it at every function with the effect.

`examples/core/user_effects/` is a runnable project with two effects in two modules; its `src/main_invalid.aic` shows the errors.

## Foreign (`extern`) functions

The checker cannot see inside C code, so an `extern` declaration must state its effects. Callers then inherit them through the normal rules above. This closes the hole where a pure function could print through `puts` inside `unsafe { ... }` (VERIFY-T7, #488).

- Every `extern "C" fn` declaration needs an `effects { ... }` clause. A declaration without one reports `E2010`.
- `effects { }` (empty) declares a pure C function, such as `abs`. It is a trusted claim, like the effects on an `intrinsic fn`: the compiler cannot verify it, so only use it for functions with no observable side effects.
- Extern effects use the same names as other functions (`E2003` for an unknown name, `E2004` for a duplicate).
- `capabilities`, `requires` and `ensures` stay off extern declarations (`E1066`). Authority belongs to the callers: the direct-call rule (`E2001`), the transitive rule (`E2005`), the capability rule (`E2009`) and contract purity (`E2002`) apply to an extern call exactly as to any other call.
- `unsafe` still marks the call boundary (`E2122`); it does not waive effects.

Design note: the alternative was one implicit `ffi` effect on every extern call. Declared per-function effects were chosen because they reuse the existing effect and capability names, let a pure C helper stay callable from pure code, and tell callers what the foreign code actually does (`io`, `fs`, `net`, ...) instead of one opaque bucket.

```aic
extern "C" fn putchar(c: Int32) -> Int32 effects { io };
extern "C" fn abs(x: Int32) -> Int32 effects { };

fn magnitude(x: Int32) -> Int32 {
    unsafe { abs(x) }              // pure: allowed in a pure function
}

fn newline() -> Int32 effects { io } capabilities { io } {
    unsafe { putchar(10i32) }      // without `effects { io }` this reports E2001
}
```

Runnable example: `examples/core/extern_effects.aic`.

## Panic and divergence

Two effects describe how control can leave a function instead of what it touches (VERIFY-T2, #487):

- `panic`: the function may panic on purpose. A panic ends the task that it comes from, or the program when that is `main`, and releases everything on its way ([Panics](memory.md#panics)). `std.panic.catch` stops it earlier, but does not remove the effect: a function with `panic.catch(|| io.panic("no"))` declares `panic` too. `std.io.panic(msg)` has `effects { panic }`, so every function that can reach an explicit panic declares it, through the direct-call (`E2001`) and transitive (`E2005`) rules. A function that can fail no longer needs `io` for it, so it can stay otherwise pure.
- `diverge`: the function may never return. A `loop` (or `while true`) that no `break`, `return` or `?` can leave requires `diverge` (`E2001` at the loop and on the function), and callers inherit it like any other effect. Loops inside closures count for the closure, and a `break` of a nested loop does not leave the outer one.

Neither effect needs a capability. Both are rejected in contracts like any other effect (`E2002`).

`unreachable(msg)` is a builtin for code that must never run: it needs no import, never returns (so it fits any expected type, for example a `match` arm) and panics with `msg` when it does run. It has the `panic` effect. The machine-applicable fix for a non-exhaustive `match` adds arms that call it (DIAG-T2, #465); see `aic diag apply-fixes` in `docs/cli-contract.md`.

```aic
import std.io;

fn checked(x: Int) -> Int effects { panic } {
    if x < 0 { panic("negative input") } else { x }
}

fn serve_forever() -> () effects { diverge } {
    loop {
        ()
    }
}
```

What the effects do not track: run-time traps that every function can hit without declaring anything (integer overflow, division by zero, an index out of range, a failed run-time contract check), and loops or recursion that end only for some inputs. Use a `total` function when a caller needs the guarantee that a call returns.

## Total functions

`total fn` (or `total unsafe fn`, with `pub` before it, also on impl methods) declares that the function returns a value for every input that satisfies its `requires`: it never panics and never runs forever. `total` is a contextual keyword, so it stays usable as a name (`let total = 0;`). It cannot mark `async fn`, `extern` or `intrinsic` declarations, or trait method signatures (`E1371`).

The checker accepts a total function only when every part of its body is known to finish:

| Rule | Code |
|---|---|
| It does not declare `panic` or `diverge`, and calls no function that has either. | `E2012` |
| It calls only `total` functions and methods, enum variant and struct constructors, casts, and the integer `wrapping_*`/`checked_*`/`saturating_*` and conversion methods. Closures, function values, trait and `dyn` methods and functions without `total` are rejected. | `E2013` |
| Its loops are `for i in a..b` or `for i in a..=b` (the counter only grows toward an end fixed at the start). `while`, `loop` and `for` over an iterator are rejected, and so is recursion: a call that leads back to the caller through total functions. | `E2014` |
| No operation can trap: integer `+`, `-`, `*`, unary `-` and `op=` must provably fit their type; `/` and `%` need a divisor that cannot be zero (and, for signed types, cannot be `-1` while the dividend can be the minimum); no indexing or element assignment; no call to a function whose `requires` stays a run-time check; no own `ensures` that stays a run-time check; no struct with an `invariant` that is constructed or changed, also by a `&mut self` method on a part of it; no `assert`; no [constant of a trait](./generics.md#associated-constants) that an `impl` with type parameters computes with arithmetic, because its value is not known before the program runs. | `E2015` |

Overflow and division are proven with the facts code generation uses to drop checks: integer literals, the declared type of a local or parameter (`UInt8` is `0..=255`), a cast of a local (`b as Int`), division or remainder by a literal, and `requires` bounds on parameters that the body never rebinds or assigns (`requires n >= 0 && n <= 1000`). A mutable binding, a field and a call result count with their type's full range. Write `wrapping_*`, `checked_*` or `saturating_*` when no such bound exists.

```aic
total fn clamp(x: Int, lo: Int, hi: Int) -> Int {
    if x < lo { lo } else if x > hi { hi } else { x }
}

total fn sum_to(n: Int) -> Int requires n >= 0 && n <= 1000 {
    let mut total = 0;
    for i in 0..=n {
        total = total.saturating_add(i);
    };
    total
}
```

Limits of the current rules, each tracked by a later roadmap item:

- Recursion and other loops need a termination measure (`decreases`, VERIFY-T4, #490).
- A function checks its `requires` clauses at run time, unless the compiler proves them for each argument. The check stays when `aic check --solver` proves a call, so total code cannot call such a function. An `Option` or a `Result` as the return type is another way to say that an argument is wrong.
- In std only the `Option` and `Result` methods that take no closure are `total` (`unwrap_or`, `is_some`, `is_none`, `ok_or`, `or`, `zip`, `is_ok`, `is_err`, `ok`, `err`). Collection and string functions are backed by runtime intrinsics, which cannot be marked `total`, so total code works on integers, `Bool`, `Char`, `Option`, `Result`, and user structs and enums.
- Allocation failure and stack exhaustion still stop the program.

Runnable example: `examples/core/total_functions.aic`.
